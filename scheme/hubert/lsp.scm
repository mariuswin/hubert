;;; lsp.scm: language servers, from the same pieces as the pages. A server
;;; is a JSON process (process-start-json); its diagnostics fill the
;;; *problems* page, whose file:line:col lines F8 walks like *compile*'s;
;;; go to definition is open-file, hover is a message. One server per
;;; project, language and window, started when you look at one of its
;;; files and its program is on PATH, the project's own (environment.scm)
;;; or Hubert's.
;;;
;;; Documents are sent whole: when opened, before each request if
;;; modified, and when saved, so diagnostics follow your saves.

(use-modules (rnrs bytevectors))

(define-option language-servers
  '(("rs" "rust" "rust-analyzer")
    ("py" "python" "pyright-langserver" "--stdio")
    ("go" "go" "gopls")
    ("nix" "nix" "nil")
    ("c" "c" "clangd") ("h" "c" "clangd") ("cpp" "cpp" "clangd")
    ("ts" "typescript" "typescript-language-server" "--stdio")
    ("js" "javascript" "typescript-language-server" "--stdio")
    ("scm" "scheme" "guile-lsp-server"))
  "File extension, LSP language id, then the server's command.")

(define-record-type server
  (fields key process root language path (mutable ready?) (mutable queue)
          (mutable next-id) pending documents))

(define *servers* (make-hash-table))    ; (window root command) -> server
(define *server-of-process* (make-hash-table))
(define next-server-process 5000)
(define *diagnostics* (make-hash-table)) ; path -> list of (line col severity message)
(define problems-buffer "*problems*")
(define problems-shown? #f)

;;; ----- paths and uris -----------------------------------------------------

(define (path->uri path)
  (string-append "file://"
                 (string-concatenate
                  (map (lambda (c)
                         (if (or (char-alphabetic? c) (char-numeric? c) (memv c '(#\/ #\- #\_ #\. #\~)))
                             (string c)
                             (string-concatenate
                              (map (lambda (b) (string-append "%" (if (< b 16) "0" "") (number->string b 16)))
                                   (bytevector->u8-list (string->utf8 (string c)))))))
                       (string->list path)))))

(define (uri->path uri)
  (let ((s (if (string-prefix? "file://" uri) (substring uri 7) uri)))
    (let loop ((i 0) (bytes '()))
      (cond ((>= i (string-length s)) (utf8->string (u8-list->bytevector (reverse bytes))))
            ((and (char=? (string-ref s i) #\%) (<= (+ i 3) (string-length s)))
             (loop (+ i 3) (cons (string->number (substring s (+ i 1) (+ i 3)) 16) bytes)))
            (else (loop (+ i 1) (append (reverse (bytevector->u8-list (string->utf8 (string (string-ref s i))))) bytes)))))))

(define (extension path)
  (let ((dot (string-rindex path #\.)) (slash (or (string-rindex path #\/) -1)))
    (and dot (> dot slash) (substring path (+ dot 1)))))

(define (json-ref obj . keys)
  ;; The value at KEYS in OBJ (an alist from JSON), or #f.
  (let loop ((o obj) (ks keys))
    (cond ((null? ks) o)
          ((and (pair? o) (assq (car ks) o)) => (lambda (e) (loop (cdr e) (cdr ks))))
          (else #f))))

(define (json-null? v) (or (not v) (eq? v 'null)))

;;; ----- servers ------------------------------------------------------------

(define (server-for path vars)
  ;; The server for PATH, started if needed with the variables VARS; #f
  ;; when there is none.
  (let* ((ext (extension path))
         (entry (and ext (assoc ext (option 'language-servers)))))
    (and entry
         (let* ((repo (repository-of (path-parent path)))
                (root (if repo (car repo) (path-parent path)))
                (command (cddr entry))
                (key (list (window-id) root command)))
           (or (hash-ref *servers* key)
               (and (on-path? (car command) (environment-path vars))
                    (start-server! key root (cadr entry) command path vars)))))))

(define (start-server! key root language command path vars)
  (let* ((process next-server-process)
         (s (make-server key process root language path #f '() 1 (make-hash-table) (make-hash-table))))
    (set! next-server-process (+ next-server-process 1))
    (hash-set! *servers* key s)
    (hash-set! *server-of-process* process s)
    (apply process-start-json process (environment-command vars command))
    (server-request! s "initialize"
                     `((processId . ,(getpid))
                       (rootUri . ,(path->uri root))
                       (workspaceFolders . #(((uri . ,(path->uri root)) (name . ,(path-last root)))))
                       (capabilities
                        (general (positionEncodings . #("utf-32" "utf-16")))
                        (textDocument
                         (synchronization (didSave . #t))
                         (publishDiagnostics (relatedInformation . #f))
                         (definition (linkSupport . #t))
                         (hover (contentFormat . #("plaintext"))))))
                     (lambda (result)
                       (process-send-json process '((jsonrpc . "2.0") (method . "initialized") (params)))
                       (server-ready?-set! s #t)
                       (for-each (lambda (m) (process-send-json process m)) (reverse (server-queue s)))
                       (server-queue-set! s '()))
                     #t)
    (message "Starting ~a in ~a" (car command) (abbreviate root))
    s))

(define (server-send! s message . now)
  (if (or (server-ready? s) (pair? now))
      (process-send-json (server-process s) message)
      (server-queue-set! s (cons message (server-queue s)))))

(define (server-notify! s method params)
  (server-send! s `((jsonrpc . "2.0") (method . ,method) (params . ,params))))

(define (server-request! s method params on-result . now)
  (let ((id (server-next-id s)))
    (server-next-id-set! s (+ id 1))
    (hash-set! (server-pending s) id on-result)
    (apply server-send! s `((jsonrpc . "2.0") (id . ,id) (method . ,method) (params . ,params)) now)))

(define (document-text path)
  (or (buffer-text path) (file-text path)))

(define (sync-document! s path)
  ;; Open PATH on the server, or send its text again.
  (let* ((docs (server-documents s))
         (version (hash-ref docs path 0))
         (uri (path->uri path)))
    (hash-set! docs path (+ version 1))
    (if (zero? version)
        (server-notify! s "textDocument/didOpen"
                        `((textDocument (uri . ,uri) (languageId . ,(server-language s))
                                        (version . 1) (text . ,(document-text path)))))
        (server-notify! s "textDocument/didChange"
                        `((textDocument (uri . ,uri) (version . ,(+ version 1)))
                          (contentChanges . #(((text . ,(document-text path))))))))))

(define (serve-file path)
  ;; Have the server of PATH, if it has one, know the file; it starts once
  ;; the project's environment is known.
  (when (and (string-prefix? "/" path) (server-key-for path)
             (file-exists? path) (not (file-is-directory? path)))
    (with-environment path
      (lambda (vars)
        (let ((s (server-for path vars)))
          (when (and s (zero? (hash-ref (server-documents s) path 0)))
            (sync-document! s path)))))))

(add-hook! 'current-changed serve-file)

(add-hook! 'environment-changed
  ;; The servers of a project whose tools are others now start again, each
  ;; in its window.
  (lambda (file)
    (define (affected window)
      (filter (lambda (s)
                (and (or (not window) (eqv? window (car (server-key s))))
                     (let ((e (environment-for (server-path s))))
                       (and e (string=? file (environment-file e))))))
              (hash-map->list (lambda (key s) s) *servers*)))
    (for-each
     (lambda (window)
       (later window
         (lambda ()
           (for-each (lambda (s)
                       ;; Forgotten first: its end is no news, and must not
                       ;; take the new server's place in the table.
                       (hash-remove! *server-of-process* (server-process s))
                       (hash-remove! *servers* (server-key s))
                       (process-stop (server-process s)))
                     (affected window))
           (let ((path (current-file)))
             (when path (serve-file path))))))
     (delete-duplicates (map (lambda (s) (car (server-key s))) (affected #f))))))

(add-hook! 'after-command
  (lambda (name)
    (when (memq name '(save save-as))
      (let* ((path (current-file))
             (s (and path (hash-ref *servers* (server-key-for path)))))
        (when s
          (sync-document! s path)
          (server-notify! s "textDocument/didSave" `((textDocument (uri . ,(path->uri path))))))))))

(define (server-key-for path)
  (let* ((ext (extension path))
         (entry (and ext (assoc ext (option 'language-servers))))
         (repo (repository-of (path-parent path))))
    (and entry (list (window-id) (if repo (car repo) (path-parent path)) (cddr entry)))))

;;; ----- what servers say ---------------------------------------------------

(add-hook! 'process-output
  (lambda (id msg)
    (let ((s (hash-ref *server-of-process* id)))
      (when (and s (pair? msg))
        (let ((rid (json-ref msg 'id)) (method (json-ref msg 'method)))
          (cond ((and method rid) (answer-server-request! s rid method msg))
                (method (server-notification! s method (json-ref msg 'params)))
                (rid (let ((k (hash-ref (server-pending s) rid)))
                       (hash-remove! (server-pending s) rid)
                       (cond ((json-ref msg 'error)
                              => (lambda (e) (message "~a: ~a" (car (caddr (server-key s)))
                                                      (or (json-ref e 'message) "error"))))
                             (k (k (json-ref msg 'result))))))))))))

(add-hook! 'process-exit
  (lambda (id code)
    (let ((s (hash-ref *server-of-process* id)))
      (when s
        (hash-remove! *server-of-process* id)
        (hash-remove! *servers* (server-key s))
        (message "Language server ~a ended (~a)" (car (caddr (server-key s))) (or code "signal"))))))

(define (answer-server-request! s rid method msg)
  ;; Requests from the server: configuration gets nulls, the rest null.
  (server-send! s `((jsonrpc . "2.0") (id . ,rid)
                    (result . ,(if (string=? method "workspace/configuration")
                                   (let ((items (json-ref msg 'params 'items)))
                                     (make-vector (if (vector? items) (vector-length items) 0) 'null))
                                   'null)))
                #t))

(define (server-notification! s method params)
  (when (string=? method "textDocument/publishDiagnostics")
    (let ((path (uri->path (json-ref params 'uri)))
          (ds (json-ref params 'diagnostics)))
      (hash-set! *diagnostics* path
                 (map (lambda (d)
                        (list (or (json-ref d 'range 'start 'line) 0)
                              (or (json-ref d 'range 'start 'character) 0)
                              (case (json-ref d 'severity) ((1) "error") ((2) "warning") ((3) "info") (else "hint"))
                              (let ((m (or (json-ref d 'message) "")))
                                (car (string-split m #\newline)))))
                      (if (vector? ds) (vector->list ds) '())))
      (when problems-shown? (problems-render!)))))

;;; ----- problems -----------------------------------------------------------

(define (problem-lines)
  ;; "path:line:col: severity: message", errors first, then by place.
  (let ((rows (hash-fold (lambda (path ds acc)
                           (append (map (lambda (d) (cons path d)) ds) acc))
                         '() *diagnostics*)))
    (map (lambda (r)
           (format "~a:~a:~a: ~a: ~a" (abbreviate (car r)) (+ 1 (cadr r)) (+ 1 (caddr r))
                   (list-ref r 3) (list-ref r 4)))
         (sort rows (lambda (a b)
                      (let ((ea (string=? (list-ref a 3) "error")) (eb (string=? (list-ref b 3) "error")))
                        (cond ((and ea (not eb)) #t)
                              ((and eb (not ea)) #f)
                              ((not (string=? (car a) (car b))) (string<? (car a) (car b)))
                              (else (< (cadr a) (cadr b))))))))))

(define (problems-render!)
  (let ((lines (problem-lines)))
    (output-buffer problems-buffer)
    (output-clear problems-buffer)
    (output-append problems-buffer
                   (if (null? lines)
                       "No problems (diagnostics come from language servers when you open and save files)"
                       (string-join lines "\n")))
    (set-places! (home-directory) lines)))

(define-command (problems)
  "Show what the language servers report (errors first) on the *problems*
page; Enter goes there, F8 and Shift+F8 walk them."
  (set! problems-shown? #t)
  (problems-render!)
  (output-buffer problems-buffer #t)
  (goto-char 0))

(define-status-segment (problems-count)
  (let ((e 0) (w 0))
    (hash-for-each (lambda (p ds)
                     (for-each (lambda (d)
                                 (cond ((string=? (caddr d) "error") (set! e (+ e 1)))
                                       ((string=? (caddr d) "warning") (set! w (+ w 1)))))
                               ds))
                   *diagnostics*)
    (if (zero? (+ e w)) "" (format "E~a W~a" e w))))

;;; ----- at the cursor ------------------------------------------------------

(define (at-cursor method on-result)
  ;; Ask the server of this file METHOD at the cursor.
  (let* ((path (current-file))
         (vars (and path (known-environment path)))
         (s (and path (or (hash-ref *servers* (server-key-for path))
                          (and vars (server-for path vars)))))
         (c (assq 'cursor (editor-context))))
    (cond ((and path (not s) (not vars) (server-key-for path))
           (serve-file path)
           (message "The project's tools are not loaded yet"))
          ((not s) (message "No language server for this file (see the language-servers option)"))
          (else
           (when (or (zero? (hash-ref (server-documents s) path 0))
                     (let ((m (assq 'modified (editor-context)))) (and m (cadr m))))
             (sync-document! s path))
           (server-request! s method
                            `((textDocument (uri . ,(path->uri path)))
                              (position (line . ,(cadr c)) (character . ,(caddr c))))
                            on-result)))))

(define (location->place loc)
  ;; (path line col) from a Location or LocationLink.
  (let ((uri (or (json-ref loc 'targetUri) (json-ref loc 'uri)))
        (start (or (json-ref loc 'targetSelectionRange 'start) (json-ref loc 'range 'start))))
    (and uri start (list (uri->path uri) (or (json-ref start 'line) 0) (or (json-ref start 'character) 0)))))

(define-command (goto-definition)
  "Go to the definition of what is at the cursor (language server)."
  (at-cursor "textDocument/definition"
             (lambda (result)
               (let* ((locs (cond ((json-null? result) '())
                                  ((vector? result) (vector->list result))
                                  (else (list result))))
                      (places (filter-map location->place locs)))
                 (cond ((null? places) (message "No definition found"))
                       ((null? (cdr places)) (apply open-file (car places)))
                       (else
                        (let ((p (pick "Definition" 'mode 'orderless
                                       'items (map (lambda (pl) (candidate (format "~a:~a" (abbreviate (car pl)) (+ 1 (cadr pl))) pl))
                                                   places))))
                          (when p (apply open-file p)))))))))

(define-command (describe-at-point)
  "Show what the language server says about what is at the cursor (hover)."
  (at-cursor "textDocument/hover"
             (lambda (result)
               (let* ((contents (and (not (json-null? result)) (json-ref result 'contents)))
                      (text (cond ((not contents) #f)
                                  ((string? contents) contents)
                                  ((json-ref contents 'value) => values)
                                  ((vector? contents)
                                   (string-join (map (lambda (c) (if (string? c) c (or (json-ref c 'value) "")))
                                                     (vector->list contents))
                                                "\n"))
                                  (else #f))))
                 (if (and text (not (string=? (string-trim-both text) "")))
                     (message "~a" (string-join (filter (lambda (l) (not (string=? (string-trim-both l) "")))
                                                        (string-split text #\newline))
                                                "  "))
                     (message "Nothing known here"))))))

(bind-all! global-map
  "F12" 'goto-definition
  "Alt+Period" 'goto-definition
  "Alt+KeyI" 'describe-at-point
  "Alt+KeyP" 'problems)
