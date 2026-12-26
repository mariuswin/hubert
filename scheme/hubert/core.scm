;;; core.scm: Hubert's Scheme runtime, loaded first.
;;;
;;; The boundary to Rust is four foreign procedures; everything else here
;;; is plain Scheme:
;;;
;;;   (%next-event)       wait for the next event from the editor
;;;   (%request data)     ask the editor to do something; returns at once,
;;;                       and requests are applied in the order sent
;;;   (%query data)       ask the editor for information; waits for the
;;;                       answer, which reflects every earlier request
;;;   (%set-keymaps data) publish the keymaps to the Rust key dispatcher
;;;
;;; Data is plain: numbers, strings, symbols, booleans, lists, vectors.
;;; Procedures never cross; Scheme keeps them and Rust refers to them by id.

(define %next-event (foreign-procedure "hubert_next_event" () scheme-object))
(define %request (foreign-procedure "hubert_request" (scheme-object) void))
(define %query (foreign-procedure "hubert_query" (scheme-object) scheme-object))
(define %set-keymaps (foreign-procedure "hubert_set_keymaps" (scheme-object) void))
(define %log (foreign-procedure "hubert_log" (scheme-object) void))

;;; ----- messages and errors ------------------------------------------------

(define (message fmt . args)
  "Show a message in the status line (format directives as in `format`)."
  (%request (list 'message (apply format fmt args))))

(define (log-line fmt . args)
  (%log (apply format fmt args)))

(define (condition->string c)
  (call-with-string-output-port
    (lambda (p)
      (if (condition? c) (display-condition c p) (write c p)))))

;;; ----- commands -----------------------------------------------------------

;; A command is a procedure of no arguments with a name and a docstring.
;; Built-in commands are carried out by Rust; when a key is bound to one,
;; the Rust dispatcher runs it without waiting for this thread.
(define-record-type command
  (fields name doc proc kind))          ; kind: scheme or builtin

(define *commands* (make-eq-hashtable))

(define (register-command! name doc proc kind)
  (hashtable-set! *commands* name (make-command name doc proc kind))
  (keymaps-changed!))

(define (find-command name) (hashtable-ref *commands* name #f))

(define (all-commands)
  (let-values (((keys vals) (hashtable-entries *commands*)))
    (list-sort (lambda (a b) (string<? (symbol->string (command-name a))
                                       (symbol->string (command-name b))))
               (vector->list vals))))

;; (define-command (name) "Docstring." body ...)
(define-syntax define-command
  (syntax-rules ()
    ((_ (name) doc body ...)
     (begin
       (define (name) body ...)
       (register-command! 'name doc name 'scheme)))))

;; (define-builtin name "Docstring.") declares a command carried out in Rust.
;; Calling it from Scheme sends the request; it applies to whatever has the
;; keyboard focus.
(define-syntax define-builtin
  (syntax-rules ()
    ((_ name doc)
     (begin
       (define (name) (%request '(builtin name)))
       (register-command! 'name doc name 'builtin)))))

(define (run-command name)
  "Run the command called NAME (a symbol)."
  (let ((c (find-command name)))
    (if c
        ((command-proc c))
        (message "No command ~a" name))))

;;; ----- keymaps ------------------------------------------------------------

;; A keymap maps key sequences to command names. Keys are named by their
;; position on the keyboard, as in the W3C KeyboardEvent.code standard:
;; "Ctrl+KeyZ", "Alt+ArrowUp", "F2"; a sequence is space-separated:
;; "Alt+KeyO KeyB". A single character such as "." or "(" matches the
;; character the key produces on the current layout instead.
(define-record-type keymap
  (fields name (mutable bindings)))     ; alist: keys-string -> command

(define *keymaps* '())                  ; name -> keymap
(define *keymap-stacks* '())            ; context -> list of keymap names
(define *keymaps-dirty* #t)

(define *key-positions* 'physical)

(define (keymaps-changed!) (set! *keymaps-dirty* #t))

(define (set-key-positions! how)
  "How code names like \"Ctrl+KeyZ\" match: 'physical (the key at that
position, whatever the layout says; the default) or 'layout (the key
labelled Z on the current layout)."
  (unless (memq how '(physical layout))
    (error 'set-key-positions! "expected 'physical or 'layout" how))
  (set! *key-positions* how)
  (keymaps-changed!))

(define (make-named-keymap name)
  (let ((km (make-keymap name '())))
    (set! *keymaps* (cons (cons name km) (remq (assq name *keymaps*) *keymaps*)))
    (keymaps-changed!)
    km))

(define-syntax define-keymap
  (syntax-rules ()
    ((_ name) (define name (make-named-keymap 'name)))))

(define (bind! km keys command)
  "Bind KEYS (a string) in keymap KM to COMMAND (a symbol); #f unbinds."
  (keymap-bindings-set! km
    (let ((rest (remp (lambda (b) (string=? (car b) keys)) (keymap-bindings km))))
      (if command (cons (cons keys command) rest) rest)))
  (keymaps-changed!))

(define (bind-all! km . pairs)
  "(bind-all! km \"Ctrl+KeyS\" 'save \"F2\" 'rename ...)"
  (let loop ((p pairs))
    (unless (null? p)
      (bind! km (car p) (cadr p))
      (loop (cddr p)))))

(define (set-keymap-stack! context names)
  "Keymaps searched, first to last, when CONTEXT has the focus. Contexts:
text (an editor), picker (a search prompt), dired (the file browser),
dired-rename (the file browser while renaming)."
  (set! *keymap-stacks* (cons (cons context names) (remq (assq context *keymap-stacks*) *keymap-stacks*)))
  (keymaps-changed!))

(define (keymap-stack context)
  (let ((s (assq context *keymap-stacks*))) (if s (cdr s) '())))

(define (lookup-key context keys)
  "The command KEYS (a string) runs in CONTEXT, or #f."
  (let loop ((names (keymap-stack context)))
    (and (pair? names)
         (let* ((km (cdr (or (assq (car names) *keymaps*) (cons #f (make-keymap #f '())))))
                (b (assoc keys (keymap-bindings km))))
           (if b (cdr b) (loop (cdr names)))))))

(define (keys-for-command name)
  "Every key sequence bound to command NAME, in any keymap."
  (apply append
    (map (lambda (entry)
           (map car (filter (lambda (b) (eq? (cdr b) name)) (keymap-bindings (cdr entry)))))
         *keymaps*)))

(define (publish-keymaps!)
  (when *keymaps-dirty*
    (set! *keymaps-dirty* #f)
    (%set-keymaps
      (list
        (list 'positions *key-positions*)
        (cons 'stacks *keymap-stacks*)
        (cons 'maps
              (map (lambda (entry)
                     (cons (car entry)
                           (map (lambda (b)
                                  (let ((c (find-command (cdr b))))
                                    (list (car b) (cdr b)
                                          (if (and c (eq? (command-kind c) 'builtin)) 'builtin 'scheme))))
                                (keymap-bindings (cdr entry)))))
                   *keymaps*))))))

;; Key names for people: "Ctrl+Shift+KeyO" -> "Ctrl+Shift+O",
;; "Alt+ArrowUp" -> "Alt+Up", "Digit1" -> "1".
(define (key-label keys)
  (define (strip-prefix s prefix)
    (let ((n (string-length prefix)))
      (and (> (string-length s) n) (string=? prefix (substring s 0 n)) (substring s n (string-length s)))))
  (define (label-key k)
    (let loop ((i (- (string-length k) 1)))
      (cond ((< i 1) (label-base k))
            ((and (char=? (string-ref k i) #\+) (< i (- (string-length k) 1)))
             (string-append (substring k 0 (+ i 1)) (label-base (substring k (+ i 1) (string-length k)))))
            (else (loop (- i 1))))))
  (define (label-base b)
    (or (let ((r (strip-prefix b "Key"))) (and r (= (string-length r) 1) r))
        (strip-prefix b "Digit")
        (strip-prefix b "Arrow")
        b))
  (let loop ((chars (string->list keys)) (word '()) (out '()))
    (cond ((null? chars)
           (let ((words (reverse (if (null? word) out (cons (list->string (reverse word)) out)))))
             (if (null? words) ""
                 (fold-left (lambda (acc w) (string-append acc " " w)) (label-key (car words))
                            (map label-key (cdr words))))))
          ((char=? (car chars) #\space)
           (loop (cdr chars) '() (if (null? word) out (cons (list->string (reverse word)) out))))
          (else (loop (cdr chars) (cons (car chars) word) out)))))

(define (shortest-key name)
  "The shortest key sequence bound to command NAME, as a label, or #f."
  (let ((keys (keys-for-command name)))
    (and (pair? keys)
         (key-label (fold-left (lambda (best k) (if (< (string-length k) (string-length best)) k best))
                               (car keys) (cdr keys))))))

;;; ----- hooks --------------------------------------------------------------

(define *hooks* (make-eq-hashtable))

(define (add-hook! hook proc)
  "Run PROC when HOOK happens. Hooks: after-command (with the command name)."
  (hashtable-update! *hooks* hook (lambda (l) (append l (list proc))) '()))

(define (remove-hook! hook proc)
  (hashtable-update! *hooks* hook (lambda (l) (remq proc l)) '()))

(define (run-hook hook . args)
  (for-each (lambda (p) (apply p args)) (hashtable-ref *hooks* hook '())))

;;; ----- the event loop -----------------------------------------------------

;; Commands that wait (for a picker, a prompt) suspend: `await` stores the
;; rest of the command as a continuation and returns to the loop, so other
;; events keep being handled. The editor's answer resumes it.
(define *escape* #f)                    ; leaves the event being handled
(define *waiting* (make-eqv-hashtable)) ; id -> continuation
(define *previews* (make-eqv-hashtable)); id -> procedure
(define *next-id* 0)
(define slow-command-ms 50)

(define (next-id!) (set! *next-id* (+ *next-id* 1)) *next-id*)

(define (await kind . args)
  "Send request (KIND id ARGS ...) and wait for the editor's answer."
  (let ((id (next-id!)))
    (call/cc
      (lambda (k)
        (hashtable-set! *waiting* id k)
        (%request (cons* kind id args))
        (*escape* 'suspended)))))

(define (now-ms)
  (let ((t (current-time 'time-monotonic)))
    (+ (* 1000.0 (time-second t)) (/ (time-nanosecond t) 1e6))))

(define (guarded what thunk)
  ;; Errors are reported, never fatal. The handler uses the current
  ;; *escape*, so it also works after the command was suspended and resumed.
  (with-exception-handler
    (lambda (c)
      (let ((msg (condition->string c)))
        (log-line "error in ~a: ~a" what msg)
        (message "Error in ~a: ~a" what msg)
        (*escape* 'error)))
    thunk))

(define (run-command-event name)
  (let ((c (find-command name)))
    (if (not c)
        (message "No command ~a" name)
        (let ((t0 (now-ms)))
          (guarded name (command-proc c))
          (let ((ms (- (now-ms) t0)))
            (when (> ms slow-command-ms)
              (log-line "slow command ~a: ~,1f ms" name ms)))
          (guarded 'after-command (lambda () (run-hook 'after-command name)))))))

(define (handle-event ev)
  (call/cc
    (lambda (k)
      (set! *escape* k)
      (case (car ev)
        ((command) (run-command-event (cadr ev)))
        ((resume)
         (let* ((id (cadr ev)) (cont (hashtable-ref *waiting* id #f)))
           (hashtable-delete! *waiting* id)
           (hashtable-delete! *previews* id)
           (when cont (cont (caddr ev)))))
        ((preview)
         (let ((p (hashtable-ref *previews* (cadr ev) #f)))
           (when p (guarded 'preview (lambda () (p (caddr ev)))))))
        ((builtin-ran)                    ; a key ran a built-in in Rust
         (guarded 'after-command (lambda () (run-hook 'after-command (cadr ev)))))
        ((eval)
         (guarded 'eval (lambda () (eval (read (open-string-input-port (cadr ev)))))))
        (else (log-line "unknown event ~s" ev))))))

(define (hubert-main-loop)
  (publish-keymaps!)
  (%request '(ready))
  (let loop ()
    (let ((ev (%next-event)))
      (unless (eq? (car ev) 'quit)
        (handle-event ev)
        (publish-keymaps!)
        ;; Tell the dispatcher this event is finished (or suspended), so
        ;; keys queued behind it run.
        (unless (eq? (car ev) 'builtin-ran) (%request '(done)))
        (loop)))))

;;; ----- editor information -------------------------------------------------

(define (current-directory*)
  "The folder of the file browser or the current file, else the working folder."
  (%query '(current-directory)))
(define (home-directory) (%query '(home)))
(define (project-root dir)
  "The nearest folder above DIR with a .git, else DIR."
  (%query (list 'project-root dir)))
(define (current-file) "The path of the current file, or #f." (%query '(current-file)))
(define (dired-directory) "The folder the file browser shows, or #f." (%query '(dired-directory)))
(define (buffer-list)
  "The open buffers: a list of (name detail modified?)."
  (%query '(buffers)))

(define (abbreviate path)
  "PATH with the home folder written as ~."
  (let ((home (home-directory)))
    (if (and (>= (string-length path) (string-length home))
             (string=? home (substring path 0 (string-length home)))
             (or (= (string-length path) (string-length home))
                 (char=? #\/ (string-ref path (string-length home)))))
        (string-append "~" (substring path (string-length home) (string-length path)))
        path)))

;;; ----- editor actions -----------------------------------------------------

(define (open-file path . at)
  "Open PATH (a file or folder); optional line and column, 0-based."
  (%request (cons* 'open path at)))
(define (open-folder path . focus)
  "Show PATH in the file browser, optionally with the cursor on FOCUS."
  (%request (cons* 'open-dir path focus)))
(define (goto-char pos) "Move the cursor to character POS." (%request (list 'goto-char pos)))
(define (switch-to-buffer i) (%request (list 'switch-buffer i)))
(define (insert text) "Insert TEXT at every cursor." (%request (list 'insert text)))

(define (visit target)
  "Go to what a picker returned: (file path [line col]), (dir path),
(char pos) or (buffer index)."
  (case (car target)
    ((file) (apply open-file (cdr target)))
    ((dir) (open-folder (cadr target)))
    ((char) (goto-char (cadr target)))
    ((buffer) (switch-to-buffer (cadr target)))
    (else (message "Cannot visit ~s" target))))

;;; ----- pickers ------------------------------------------------------------

(define (candidate text value . opt)
  "A picker entry showing TEXT; picking it returns VALUE.
Optional: detail (shown dimmed at the right), group (index into groups)."
  (vector text value
          (if (pair? opt) (car opt) "")
          (if (and (pair? opt) (pair? (cdr opt))) (cadr opt) 0)))

(define (pick prompt . options)
  "Open a picker and wait for the choice; #f if cancelled.
OPTIONS is a property list:
  'mode 'orderless | 'fuzzy        matching (Alt+Z switches)
  'scheme 'default | 'path         fzf scoring scheme
  'items (list (candidate ...))    entries from Scheme
  'sources (list source ...)       entries from Rust, streamed:
      (walk ROOT files|dirs LIMIT [GROUP])  like fd
      (grep ROOT)                  like ripgrep, live
      (zoxide [GROUP])  (recent-dirs [GROUP])
      (recent-files)  (buffer-lines)  (buffers)
  'dedupe #t                       drop entries an earlier source had
  'groups (list title ...)         group titles
  'preview PROC                    called with an entry on Alt+. (default for
                                   Rust entries: visit it)
  'live #t                         call the preview as the selection moves
  'initial N                       entry selected first
  'input #t                        no entries: return (input TEXT)
A Rust entry comes back as (file path [line col]), (dir path),
(char pos) or (buffer index); a Scheme entry as its value."
  (let* ((items (let ((i (memq 'items options))) (if i (list->vector (cadr i)) '#())))
         (preview (let ((p (memq 'preview options)))
                    (cond (p (cadr p))
                          ((memq 'items options) #f)
                          (else visit))))
         (spec (let loop ((o options) (acc '()))
                 (cond ((null? o) (reverse acc))
                       ((eq? (car o) 'items)
                        (loop (cddr o)
                              (cons (cons 'items
                                          (map (lambda (c) (list (vector-ref c 0) (vector-ref c 2) (vector-ref c 3)))
                                               (vector->list items)))
                                    acc)))
                       ((eq? (car o) 'preview) (loop (cddr o) (cons '(preview . #t) acc)))
                       (else (loop (cddr o) (cons (cons (car o) (cadr o)) acc))))))
         (id (next-id!)))
    (when preview (hashtable-set! *previews* id
                                  (lambda (r) (preview (resolve-pick r items)))))
    (let ((r (call/cc
               (lambda (k)
                 (hashtable-set! *waiting* id k)
                 (%request (list 'picker id (cons (cons 'prompt prompt) spec)))
                 (*escape* 'suspended)))))
      (resolve-pick r items))))

(define (resolve-pick r items)
  (cond ((not r) #f)
        ((and (pair? r) (eq? (car r) 'item)) (vector-ref items (cadr r)))
        (else r)))

(define (read-string prompt)
  "Ask for a line of text; #f if cancelled."
  (let ((r (pick prompt 'input #t)))
    (and r (cadr r))))
