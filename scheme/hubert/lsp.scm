;;; lsp.scm: language servers, from the same pieces as the pages. A server
;;; is a JSON process (process-start-json); its diagnostics fill the
;;; *problems* page, whose file:line:col lines F8 walks like *compile*'s;
;;; go to definition is open-file, hover is a message, completion a picker,
;;; rename and formatting are edit-text. One server per
;;; project, language and window, started when you look at one of its
;;; files and its program is on PATH, the project's own (environment.scm)
;;; or Hubert's.
;;;
;;; Documents are sent whole: when opened, when their text has rested a
;;; moment (text-changed), before each request if modified, and when saved.

(use-modules (rnrs bytevectors))

(define-option language-servers
  '(("rs" "rust" "rust-analyzer")
    ("py" "python" "pyright-langserver" "--stdio")
    ("go" "go" "gopls")
    ("nix" "nix" "nil")
    ("c" "c" "clangd" "--limit-results=1000") ("h" "c" "clangd" "--limit-results=1000")
    ("cpp" "cpp" "clangd" "--limit-results=1000")
    ("ts" "typescript" "typescript-language-server" "--stdio")
    ("js" "javascript" "typescript-language-server" "--stdio")
    ("scm" "scheme" "guile-lsp-server"))
  "File extension, LSP language id, then the server's command.")

(define-record-type server
  (fields key process root language path (mutable ready?) (mutable queue)
          (mutable next-id) pending documents (mutable capabilities)))

(define *servers* (make-hash-table))    ; (window root command) -> server
(define *server-of-process* (make-hash-table))
(define next-server-process 5000)
(define *diagnostics* (make-hash-table)) 
; path -> list of (line col severity message end-line end-col number)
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
         (s (make-server key process root language path #f '() 1 (make-hash-table) (make-hash-table) '())))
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
                         (hover (contentFormat . #("plaintext")))
                         (completion
                          (completionItem (snippetSupport . #f)
                                          (resolveSupport (properties . #("additionalTextEdits")))))
                         (rename (prepareSupport . #f))
                         (formatting (dynamicRegistration . #f)))
                        (workspace (workspaceEdit (documentChanges . #t)))))
                     (lambda (result)
                       (server-capabilities-set! s (or (json-ref result 'capabilities) '()))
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

(define* (server-request! s method params on-result #:optional now? on-error)
  ;; ON-RESULT gets the answer. An error is a message, or ON-ERROR's.
  (let ((id (server-next-id s)))
    (server-next-id-set! s (+ id 1))
    (hash-set! (server-pending s) id (cons on-result on-error))
    (let ((m `((jsonrpc . "2.0") (id . ,id) (method . ,method) (params . ,params))))
      (if now? (server-send! s m #t) (server-send! s m)))))

(define (server-can? s . keys)
  ;; Whether the server said it can do what KEYS lead to (true or options).
  (let ((v (apply json-ref (server-capabilities s) keys)))
    (and v (not (eq? v 'null)))))

(define (document-text path)
  (or (buffer-text path) (file-text path)))

;; Columns are characters here. A server that does not count so (it says
;; which it chose) counts UTF-16 units: two for a character past U+FFFF.
(define (counts-units? s)
  (not (equal? (json-ref (server-capabilities s) 'positionEncoding) "utf-32")))

(define (units->chars line units)
  (let loop ((i 0) (u 0))
    (if (or (>= u units) (>= i (string-length line)))
        (+ i (max 0 (- units u)))
        (loop (+ i 1) (+ u (if (> (char->integer (string-ref line i)) #xffff) 2 1))))))

(define (chars->units line chars)
  (+ chars (string-count line (lambda (c) (> (char->integer c) #xffff)) 0 (min chars (string-length line)))))

(define (column-reader s path)
  ;; A procedure: the character column of the server's (LINE COLUMN) in PATH.
  (let ((text (and (counts-units? s) (or (buffer-text path) (and (file-exists? path) (file-text path))))))
    (if (and text (string-any (lambda (c) (> (char->integer c) #xffff)) text))
        (let ((lines (list->vector (string-split text #\newline))))
          (lambda (line col)
            (if (< line (vector-length lines)) (units->chars (vector-ref lines line) col) col)))
        (lambda (line col) col))))

(define (range->place range column)
  ;; (line col line col) of a Range, its columns through COLUMN.
  (let ((l1 (or (json-ref range 'start 'line) 0)) (c1 (or (json-ref range 'start 'character) 0))
        (l2 (or (json-ref range 'end 'line) 0)) (c2 (or (json-ref range 'end 'character) 0)))
    (list l1 (column l1 c1) l2 (column l2 c2))))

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

(add-hook! 'current-changed
  (lambda (path)
    (serve-file path)
    ;; Known from before it was opened.
    (when (hash-ref *diagnostics* path) (mark-problems! path #t))))

(add-hook! 'text-changed
  (lambda (path)
    (let ((s (hash-ref *servers* (server-key-for path))))
      (when (and s (positive? (hash-ref (server-documents s) path 0)))
        (sync-document! s path)))))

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
                              => (lambda (e)
                                   (if (and k (cdr k))
                                       ((cdr k))
                                       (message "~a: ~a" (car (caddr (server-key s)))
                                                (or (json-ref e 'message) "error")))))
                             (k ((car k) (json-ref msg 'result))))))))))))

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
    (let* ((path (uri->path (json-ref params 'uri)))
           (ds (json-ref params 'diagnostics))
           (column (column-reader s path)))
      (hash-set! *diagnostics* path
                 (map (lambda (d)
                        (let ((at (range->place (json-ref d 'range) column))
                              (severity (or (json-ref d 'severity) 1)))
                          (list (car at) (cadr at)
                                (case severity ((1) "error") ((2) "warning") ((3) "info") (else "hint"))
                                (car (string-split (or (json-ref d 'message) "") #\newline))
                                (caddr at) (cadddr at) severity)))
                      (if (vector? ds) (vector->list ds) '())))
      (mark-problems! path #f)
      (when problems-shown? (problems-render!)))))

(define (mark-problems! path new?)
  (set-marks path
             (map (lambda (d) (list (car d) (cadr d) (list-ref d 4) (list-ref d 5) (list-ref d 6)))
                  (hash-ref *diagnostics* path '()))
             new?))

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

(define (with-server proc)
  ;; (PROC server path) for this file, its text as it is now known there.
  (let* ((path (current-file))
         (vars (and path (known-environment path)))
         (s (and path (or (hash-ref *servers* (server-key-for path))
                          (and vars (server-for path vars))))))
    (cond ((and path (not s) (not vars) (server-key-for path))
           (serve-file path)
           (message "The project's tools are not loaded yet"))
          ((not s) (message "No language server for this file (see the language-servers option)"))
          (else
           (when (or (zero? (hash-ref (server-documents s) path 0))
                     (let ((m (assq 'modified (editor-context)))) (and m (cadr m))))
             (sync-document! s path))
           (proc s path)))))

(define (cursor-params s path)
  (let* ((ctx (editor-context)) (c (assq 'cursor ctx)) (text (assq 'line-text ctx)))
    `((textDocument (uri . ,(path->uri path)))
      (position (line . ,(cadr c))
                (character . ,(if (and text (counts-units? s)) (chars->units (cadr text) (caddr c)) (caddr c)))))))

(define (at-cursor method on-result)
  ;; Ask the server of this file METHOD at the cursor.
  (with-server
   (lambda (s path)
     (server-request! s method (cursor-params s path) on-result))))

(define (location->place s loc)
  ;; (path line col) from a Location or LocationLink of server S.
  (let ((uri (or (json-ref loc 'targetUri) (json-ref loc 'uri)))
        (start (or (json-ref loc 'targetSelectionRange 'start) (json-ref loc 'range 'start))))
    (and uri start
         (let ((path (uri->path uri)) (line (or (json-ref start 'line) 0)))
           (list path line ((column-reader s path) line (or (json-ref start 'character) 0)))))))

(define-command (goto-definition)
  "Go to the definition of what is at the cursor (language server); in a
diff of a .vc folder, to that line of the file."
  (or (diff-goto) (find-definition)))

(define (find-definition)
  (with-server
   (lambda (s path)
     (server-request! s "textDocument/definition" (cursor-params s path)
       (lambda (result)
         (let* ((locs (cond ((json-null? result) '())
                            ((vector? result) (vector->list result))
                            (else (list result))))
                (places (filter-map (lambda (l) (location->place s l)) locs)))
           (cond ((null? places) (message "No definition found"))
                 ((null? (cdr places)) (apply open-file (car places)))
                 (else
                  (let ((p (pick "Definition" 'mode 'orderless
                                 'items (map (lambda (pl) (candidate (format "~a:~a" (abbreviate (car pl)) (+ 1 (cadr pl))) pl))
                                             places))))
                    (when p (apply open-file p)))))))))))

(define (problems-here)
  ;; What the server reports at the cursor.
  (let* ((path (current-file)) (c (assq 'cursor (or (editor-context) '())))
         (before? (lambda (l1 c1 l2 c2) (or (< l1 l2) (and (= l1 l2) (<= c1 c2))))))
    (if (and path c)
        (filter-map (lambda (d)
                      (and (before? (car d) (cadr d) (cadr c) (caddr c))
                           (before? (cadr c) (caddr c) (list-ref d 4) (list-ref d 5))
                           (format "~a: ~a" (caddr d) (cadddr d))))
                    (hash-ref *diagnostics* path '()))
        '())))

(define-command (describe-at-point)
  "Show what the language server says about what is at the cursor: the
problem underlined there, else what it is (hover)."
  (let ((problems (problems-here)))
    (if (pair? problems)
        (message "~a" (string-join problems "  "))
        (hover-at-point))))

(define (hover-at-point)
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

;;; ----- what servers change ------------------------------------------------

(define (name-char? c)
  (or (char-alphabetic? c) (char-numeric? c) (char=? c #\_)))

(define (word-in-line)
  ;; (start end text) of the name around the cursor, columns on its line.
  (let* ((ctx (editor-context)) (line (cadr (assq 'line-text ctx))) (col (caddr (assq 'cursor ctx)))
         (start (let loop ((i col)) (if (and (> i 0) (name-char? (string-ref line (- i 1)))) (loop (- i 1)) i)))
         (end (let loop ((i col)) (if (and (< i (string-length line)) (name-char? (string-ref line i))) (loop (+ i 1)) i))))
    (list start end (substring line start end))))

(define (text-edits edits column)
  ;; EDITS (an array of TextEdit) for edit-text.
  (map (lambda (e)
         (append (range->place (or (json-ref e 'range) (json-ref e 'insert)) column)
                 (list (or (json-ref e 'newText) ""))))
       (if (vector? edits) (vector->list edits) '())))

(define (completion-items result)
  (let ((items (if (vector? result) result (json-ref result 'items))))
    (sort (if (vector? items) (vector->list items) '())
          (lambda (a b)
            (string<? (or (json-ref a 'sortText) (json-ref a 'label)) (or (json-ref b 'sortText) (json-ref b 'label)))))))

(define completion-kinds
  '#("" "text" "method" "function" "constructor" "field" "variable" "class" "interface" "module"
     "property" "unit" "value" "enum" "keyword" "snippet" "color" "file" "reference" "folder"
     "constant of enum" "constant" "struct" "event" "operator" "type"))

(define (completion-candidate item)
  (let ((detail (or (json-ref item 'detail) (json-ref item 'labelDetails 'description)))
        (kind (json-ref item 'kind)))
    (candidate (string-trim-both (json-ref item 'label)) item
               (cond ((string? detail) (car (string-split detail #\newline)))
                     ((and (integer? kind) (< 0 kind (vector-length completion-kinds))) (vector-ref completion-kinds kind))
                     (else "")))))

(define (completion-edits s path item line name)
  ;; What taking ITEM changes: first the name before the cursor.
  (let ((column (column-reader s path)) (edit (json-ref item 'textEdit)))
    (cons (if (json-null? edit)
              (list line (car name) line (cadr name)
                    (or (json-ref item 'insertText) (json-ref item 'label)))
              (car (text-edits (vector edit) column)))
          (text-edits (json-ref item 'additionalTextEdits) column))))

(define (report-edit r)
  (when (string? r) (message "~a" r)))

(define-command (complete)
  "Complete the name before the cursor with what the language server knows
there; type on to narrow the list."
  (with-server
   (lambda (s path)
     (if (not (server-can? s 'completionProvider))
         (message "~a does not complete" (car (caddr (server-key s))))
         (let* ((place (lambda () (let ((c (editor-context))) (list (current-file) (assq 'cursor c) (assq 'line-text c)))))
                (here (place))
                (line (cadr (cadr here)))
                (col (caddr (cadr here)))
                (name (let ((n (word-in-line))) (list (car n) col)))
                (typed (substring (cadr (caddr here)) (car name) col))
                (take (lambda (item)
                        (report-edit (edit-text path (completion-edits s path item line name) #t)))))
           (server-request! s "textDocument/completion" (cursor-params s path)
             (lambda (result)
               ;; You went on meanwhile: the answer is about another place.
               (when (equal? here (place))
                 (let ((items (if (json-null? result) '() (completion-items result))))
                   (if (null? items)
                       (message "No completion here")
                       (let ((item (pick "Complete" 'mode 'orderless 'text typed 'go-on #t
                                         'items (map completion-candidate items))))
                         (when item
                           ;; What else it changes (an import) may come only now.
                           (if (and (server-can? s 'completionProvider 'resolveProvider)
                                    (not (json-ref item 'additionalTextEdits)))
                               (server-request! s "completionItem/resolve" item
                                                (lambda (full) (take (if (json-null? full) item full)))
                                                #f
                                                (lambda () (take item)))
                               (take item))))))))))))))

(define (workspace-edits result)
  ;; ((path . edits) ...) of a WorkspaceEdit; #f if it moves files too.
  (let ((docs (json-ref result 'documentChanges)))
    (if (vector? docs)
        (let ((docs (vector->list docs)))
          (and (every (lambda (d) (json-ref d 'textDocument)) docs)
               (map (lambda (d) (cons (uri->path (json-ref d 'textDocument 'uri)) (json-ref d 'edits))) docs)))
        (map (lambda (e) (cons (uri->path (symbol->string (car e))) (cdr e)))
             (let ((c (json-ref result 'changes))) (if (pair? c) c '()))))))

(define-command (rename-symbol)
  "Give what is at the cursor another name everywhere in the project
(language server). Open files change as one undo step and are not saved;
the others change on disk, after a question."
  (with-server
   (lambda (s path)
     (let* ((old (caddr (word-in-line)))
            (params (cursor-params s path))
            (before (buffer-text path)))
       (cond
        ((not (server-can? s 'renameProvider)) (message "~a does not rename" (car (caddr (server-key s)))))
        ((string-null? old) (message "No name at the cursor"))
        (else
         (let ((new (read-string (format "Rename ~a to" old) old)))
           (when (and new (not (string=? new old)) (not (string-null? (string-trim-both new))))
             (server-request! s "textDocument/rename" (append params `((newName . ,(string-trim-both new))))
               (lambda (result)
                 (let ((files (and (not (json-null? result)) (workspace-edits result))))
                   (cond
                    ((not files) (message "~a cannot be renamed here" old))
                    ((not (equal? before (buffer-text path))) (message "The text changed meanwhile: not renamed"))
                    (else (rename-everywhere! s files))))))))))))))

(define (rename-everywhere! s files)
  (let* ((files (filter (lambda (f) (and (vector? (cdr f)) (positive? (vector-length (cdr f))))) files))
         (places (apply + (map (lambda (f) (vector-length (cdr f))) files)))
         (closed (remp (lambda (f) (buffer-text (car f))) files)))
    (when (or (null? closed)
              (confirm (format "Change ~a in ~a?" (counted places "place") (counted (length files) "file"))
                       (format "Not open, so changed on disk: ~a"
                               (string-join (map (lambda (f) (abbreviate (car f))) closed) ", "))
                       "Rename"))
      (let* ((edits (map (lambda (f) (cons (car f) (text-edits (cdr f) (column-reader s (car f))))) files))
             (errors (filter string? (map (lambda (e) (edit-text (car e) (cdr e))) edits))))
        (if (null? errors)
            (message "Changed ~a in ~a" (counted places "place") (counted (length files) "file"))
            (message "Not everywhere: ~a" (string-join errors "; ")))))))

(define-command (format-text)
  "Format this file as its language server does."
  (with-server
   (lambda (s path)
     (let ((before (buffer-text path)))
       (if (not (server-can? s 'documentFormattingProvider))
           (message "~a does not format" (car (caddr (server-key s))))
           (server-request! s "textDocument/formatting"
             `((textDocument (uri . ,(path->uri path)))
               (options (tabSize . 4) (insertSpaces . #t)))
             (lambda (result)
               (let ((edits (text-edits result (column-reader s path))))
                 (cond ((not (equal? before (buffer-text path))) (message "The text changed meanwhile: not formatted"))
                       ((null? edits) (message "Formatted already"))
                       (else
                        (let ((r (edit-text path edits)))
                          (if (string? r) (message "~a" r) (message "Formatted")))))))))))))

(bind-all! global-map
  "Ctrl+Space" 'complete
  "Shift+F6" 'rename-symbol
  "Alt+Shift+KeyF" 'format-text
  "F12" 'goto-definition
  "Alt+Period" 'goto-definition
  "Alt+KeyI" 'describe-at-point
  "Alt+KeyP" 'problems)
