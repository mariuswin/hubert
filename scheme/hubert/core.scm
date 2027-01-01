;;; core.scm: Hubert's Scheme runtime, loaded first.
;;;
;;; The boundary to Rust is five procedures, defined by Rust before this
;;; file runs; everything else here is plain Scheme:
;;;
;;;   (%next-event)       wait for the next event from the editor
;;;   (%request data)     ask the editor to do something; returns at once,
;;;                       and requests are applied in the order sent
;;;   (%query data)       ask the editor for information; waits for the
;;;                       answer, which reflects every earlier request
;;;   (%set-keymaps data) publish the keymaps to the Rust key dispatcher
;;;   (%log string)       write a line to stderr
;;;
;;; Data is plain: numbers, strings, symbols, booleans, lists, vectors.
;;; Procedures never cross; Scheme keeps them and Rust refers to them by id.
;;;
;;; Everything runs in Guile's (guile-user) module, with the R6RS
;;; hashtables, records, sorting and list procedures available.

(use-modules (rnrs hashtables)
             (rnrs records syntactic)
             (rnrs sorting)
             ((rnrs lists) #:select (remp remq fold-left for-all exists memp assp))
             (srfi srfi-1)
             (srfi srfi-11)
             ((ice-9 format) #:prefix ice-9:))

;;; ----- Guile basics, R6RS style -------------------------------------------

(define (format fmt . args)
  "(format \"~a: ~s\" x y) returns a string; a port, #t or #f first writes
there, as in Guile's (ice-9 format). Directives: ~a ~s ~d ~% ~,1f and more."
  (if (string? fmt)
      (apply ice-9:format #f fmt args)
      (apply ice-9:format fmt args)))

(define (error who . rest)
  "Raise an error: (error 'who \"message\" irritant ...), as in R6RS, or
(error \"message\" irritant ...)."
  (if (string? who)
      (throw 'misc-error #f "~a~{ ~s~}" (list who rest) #f)
      (throw 'misc-error who "~a~{ ~s~}" (list (car rest) (cdr rest)) #f)))

(define (path-parent path)
  "PATH without its last component: \"/a/b\" -> \"/a\", \"/a\" -> \"/\"."
  (let ((i (string-rindex path #\/)))
    (cond ((not i) "")
          ((= i 0) "/")
          (else (substring path 0 i)))))

(define (path-last path)
  "The last component of PATH: \"/a/b\" -> \"b\"."
  (let ((i (string-rindex path #\/)))
    (if i (substring path (+ i 1) (string-length path)) path)))

(define (counted n what)
  "N and WHAT, with an s unless N is 1: \"3 files\"."
  (format "~a ~a~a" n what (if (= n 1) "" "s")))

;;; ----- messages and errors ------------------------------------------------

(define (message fmt . args)
  "Show a message in the status line (format directives as in `format`)."
  (%request (list 'message (apply format fmt args))))

(define (log-line fmt . args)
  (%log (apply format fmt args)))

(define (condition->string c)
  "An error (or any raised object) as a message."
  (hubert-condition->string c))

;;; ----- commands -----------------------------------------------------------

;; A command is a procedure with a name, a docstring and named string
;; arguments (most have none). Built-in commands are carried out by Rust;
;; when a key is bound to one, the Rust dispatcher runs it without waiting
;; for this thread. AI says how far the agent may go with it: free (runs
;; at once), ask (you confirm first) or never (the agent does not know it
;; exists).
(define-record-type command
  (fields name doc proc kind params ai))

(define *commands* (make-eq-hashtable))

(define (register-command! name doc proc kind . opt)
  (let ((params (if (pair? opt) (car opt) '()))
        (ai (if (and (pair? opt) (pair? (cdr opt))) (cadr opt) 'never)))
    (unless (memq ai '(free ask never))
      (error 'define-command "#:ai must be 'free, 'ask or 'never" ai))
    (hashtable-set! *commands* name (make-command name doc proc kind params ai))
    (keymaps-changed!)))

(define (find-command name) (hashtable-ref *commands* name #f))

(define (all-commands)
  (let-values (((keys vals) (hashtable-entries *commands*)))
    (list-sort (lambda (a b) (string<? (symbol->string (command-name a))
                                       (symbol->string (command-name b))))
               (vector->list vals))))

;; (define-command (name arg ...) "Docstring." [#:ai 'free|'ask|'never] body ...)
;; Without #:ai a command is never offered to the agent. Run from a key or
;; the palette, a command with arguments asks for each one.
(define-syntax define-command
  (syntax-rules ()
    ((_ (name param ...) doc #:ai level body ...)
     (begin
       (define (name param ...) body ...)
       (register-command! 'name doc name 'scheme '(param ...) level)))
    ((_ (name param ...) doc body ...)
     (begin
       (define (name param ...) body ...)
       (register-command! 'name doc name 'scheme '(param ...) 'never)))))

;; (define-builtin name "Docstring.") declares a command carried out in Rust.
;; Calling it from Scheme sends the request; it applies to whatever has the
;; keyboard focus.
(define-syntax define-builtin
  (syntax-rules ()
    ((_ name doc)
     (begin
       (define (name) (%request '(builtin name)))
       (register-command! 'name doc name 'builtin)))))

(define (call-interactively c)
  ;; Asks for each argument; #f if one was cancelled.
  (let loop ((params (command-params c)) (args '()))
    (if (null? params)
        (begin (apply (command-proc c) (reverse args)) #t)
        (let ((v (read-string (symbol->string (car params)))))
          (and v (loop (cdr params) (cons v args)))))))

(define (run-command name)
  "Run the command called NAME (a symbol), asking for its arguments."
  (let ((c (find-command name)))
    (if c
        (call-interactively c)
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
(define *buffer-keymaps* '())           ; buffer name -> keymap name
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

(define (set-buffer-keymap! name keymap)
  "Search KEYMAP (a keymap's name; #f for none) first while the buffer
without a file called NAME (an output buffer) has the focus, before the
text stack."
  (set! *buffer-keymaps*
        (let ((rest (remp (lambda (e) (string=? (car e) name)) *buffer-keymaps*)))
          (if keymap (cons (list name keymap) rest) rest)))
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
        (cons 'buffers *buffer-keymaps*)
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

;;; ----- options ------------------------------------------------------------

;; An option is a named setting with a docstring and, optionally, the list
;; of values it may take. Code reads it with (option 'name).
(define-record-type opt
  (fields name (mutable value) doc choices default))

(define *options* (make-eq-hashtable))

(define-syntax define-option
  (syntax-rules ()
    ((_ name default doc) (register-option! 'name default doc #f))
    ((_ name default doc choices) (register-option! 'name default doc choices))))

(define (register-option! name default doc choices)
  (hashtable-set! *options* name (make-opt name default doc choices default)))

(define (find-option name)
  (or (hashtable-ref *options* name #f)
      (error 'option "no such option" name)))

(define (option name)
  "The value of option NAME."
  (opt-value (find-option name)))

(define (set-option! name value)
  "Set option NAME to VALUE; runs the option-changed hook."
  (let ((o (find-option name)))
    (when (and (opt-choices o) (not (member value (opt-choices o))))
      (error 'set-option! (format "~a must be one of ~s" name (opt-choices o)) value))
    (opt-value-set! o value)
    (run-hook 'option-changed name value)))

(define (all-options)
  (let-values (((keys vals) (hashtable-entries *options*)))
    (list-sort (lambda (a b) (string<? (symbol->string (opt-name a)) (symbol->string (opt-name b))))
               (vector->list vals))))

;;; ----- hooks --------------------------------------------------------------

(define *hooks* (make-eq-hashtable))

;; What each hook is for and what its procedures get, for add-hook! and the
;; *help* page.
(define *hook-docs* '())
(define (define-hook! name doc)
  "Describe hook NAME, for the *help* page."
  (set! *hook-docs* (append (remp (lambda (e) (eq? (car e) name)) *hook-docs*)
                            (list (list name doc)))))
(for-each (lambda (h) (apply define-hook! h))
  '((after-command "A command ran: its name.")
    (option-changed "An option got a value: its name, the value.")
    (dired-visit "The file browser shows a folder: the folder.")
    (process-output "A process wrote a line: the process id, the line.")
    (process-exit "A process ended: its id, the exit code or #f.")
    (shell-event "A shell page's Bash did something: the shell id, what, data.")
    (proposal-answered "You answered the agent's edit: a note for the agent.")
    (repl-input "`hubert --repl` sent something: the connection, the input.")
    (environment-changed "A project's tools are loaded: the file that describes them.")
    (files-changed "Files were copied, moved, renamed, made or deleted: their paths, old and new.")
    (file-saved "A file was saved: its path.")
    (text-changed "A file's text changed and then rested a moment: its path.")
    (current-changed "You look at something else: its path or buffer name.")
    (tick "Every ten seconds; the status segments are refreshed after it.")))

(define (add-hook! hook proc)
  "Run PROC when HOOK happens. *hook-docs* lists the hooks."
  (hashtable-update! *hooks* hook (lambda (l) (append l (list proc))) '()))

(define (remove-hook! hook proc)
  (hashtable-update! *hooks* hook (lambda (l) (remq proc l)) '()))

(define (run-hook hook . args)
  (for-each (lambda (p) (apply p args)) (hashtable-ref *hooks* hook '())))

;; Work for another event: what waits for something that ends elsewhere goes
;; on in its own window, and an error in it is its own.
(define *later* (make-eqv-hashtable))   ; id -> thunk

(define (later window thunk)
  "Run THUNK soon, as an event of WINDOW (a number, see window-id); never
if that window is closed."
  (let ((id (next-id!)))
    (hashtable-set! *later* id thunk)
    (%request (list 'run-hook window 'later id))))

(add-hook! 'later
  (lambda (id)
    (let ((thunk (hashtable-ref *later* id #f)))
      (hashtable-delete! *later* id)
      (when thunk (thunk)))))

;;; ----- the status line ----------------------------------------------------

(define (set-status-line! context left right . separator)
  "Lay out the status line for CONTEXT (text or dired). LEFT and RIGHT are
lists of segments: a built-in segment name, a string, a segment from
define-status-segment, or a list of segments joined by single spaces.
Empty segments are left out; the rest are joined by SEPARATOR (default
three spaces). Built-in segments: modified name path message position
cursors lines language line-ending wrap encoding mode-name chosen entries
hidden."
  (%request (cons* 'status-line context left right separator)))

;; Segments computed in Scheme: a procedure of no arguments returning a
;; string, run after every event and every ten seconds (the tick hook), so
;; a clock keeps time (keep it quick, and it must not wait).
;; Its text goes to the editor only when it changed.
(define *status-segments* '())          ; ((name . proc) ...), in order
(define *status-texts* '())

(define-syntax define-status-segment
  (syntax-rules ()
    ((_ (name) body ...)
     (register-status-segment! 'name (lambda () body ...)))))

(define (register-status-segment! name proc)
  (set! *status-segments*
        (append (remp (lambda (e) (eq? (car e) name)) *status-segments*)
                (list (cons name proc)))))

(define (segment-text name proc)
  (with-exception-handler
    (lambda (c)
      (log-line "error in status segment ~a: ~a" name (condition->string c))
      "!")
    (lambda ()
      (let ((v (proc)))
        (cond ((string? v) v)
              ((not v) "")
              (else (format "~a" v)))))
    #:unwind? #t))

(define (update-status-segments!)
  (unless (null? *status-segments*)
    (let ((texts (map (lambda (e) (list (car e) (segment-text (car e) (cdr e)))) *status-segments*)))
      (unless (equal? texts *status-texts*)
        (set! *status-texts* texts)
        (%request (list 'status-segments texts))))))

;;; ----- the event loop -----------------------------------------------------

;; Commands that wait (for a picker, a prompt) suspend: `await` aborts to
;; the prompt around the event being handled, which stores the rest of the
;; command (a delimited continuation) and returns to the loop, so other
;; events keep being handled. The editor's answer resumes it.
(define *event-prompt* (make-prompt-tag 'hubert-event))
(define *waiting* (make-eqv-hashtable)) ; id -> continuation
(define *previews* (make-eqv-hashtable)); id -> procedure
(define *next-id* 0)
(define slow-command-ms 50)
(define *waited* #f)                    ; the running command waited (not slow)

(define (next-id!) (set! *next-id* (+ *next-id* 1)) *next-id*)

(define (suspend id request)
  ;; Leave the event, keeping the rest of the command under ID, and send
  ;; REQUEST; returns the answer once the editor sends it. Without a
  ;; REQUEST (#f), resume-waiting gives the answer.
  (abort-to-prompt *event-prompt* id request))

(define (resume-waiting id answer)
  "Go on, in the event being handled, with what was suspended under ID."
  (let ((k (hashtable-ref *waiting* id #f)))
    (hashtable-delete! *waiting* id)
    (when k (k answer))))

(define (await kind . args)
  "Send request (KIND id ARGS ...) and wait for the editor's answer."
  (let ((id (next-id!)))
    (set! *waited* #t)
    (suspend id (cons* kind id args))))

(define (now-ms)
  (/ (* 1000.0 (get-internal-real-time)) internal-time-units-per-second))

(define (interrupted? c)
  (and (exception? c) (false-if-exception (eq? (exception-kind c) 'interrupted))))

(define (guarded what thunk)
  ;; Errors are reported, never fatal: the handler leaves the event being
  ;; handled (also after the command was suspended and resumed).
  (with-exception-handler
    (lambda (c)
      (if (interrupted? c)
          (message "Stopped ~a" what)
          (let ((msg (condition->string c)))
            (log-line "error in ~a: ~a" what msg)
            (message "Error in ~a: ~a" what msg)))
      (abort-to-prompt *event-prompt* #f #f))
    thunk))

;; Escape while an event runs too long: the UI thread sends SIGUSR2, and
;; Guile runs this handler on the Scheme thread at the next safe point,
;; inside the event, whose guard reports "Stopped". Between events the
;; signal is ignored, so it cannot end the loop.
(define *in-event* #f)
(define (install-interrupt-handler!)
  (sigaction SIGUSR2 (lambda (sig) (when *in-event* (throw 'interrupted)))))

;; What ran lately, newest first: ((name times ms-or-#f) ...). The same
;; command again only counts up.
(define *recent-commands* '())
(define (note-command! name ms)
  (set! *recent-commands*
        (if (and (pair? *recent-commands*) (eq? (caar *recent-commands*) name))
            (cons (list name (+ 1 (cadar *recent-commands*)) ms) (cdr *recent-commands*))
            (let ((l (cons (list name 1 ms) *recent-commands*)))
              (if (> (length l) 100) (list-head l 100) l)))))

(define (run-command-event name)
  (let ((c (find-command name)))
    (if (not c)
        (message "No command ~a" name)
        (let ((t0 (now-ms)))
          (set! *waited* #f)
          (guarded name (lambda () (call-interactively c)))
          (let ((ms (- (now-ms) t0)))
            (note-command! name (and (not *waited*) ms))
            (when (and (> ms slow-command-ms) (not *waited*))
              (log-line "slow command ~a: ~,1f ms" name ms)))
          (guarded 'after-command (lambda () (run-hook 'after-command name)))))))

(define (handle-event ev)
  (call-with-prompt *event-prompt*
    (lambda ()
      (dynamic-wind
        (lambda () (set! *in-event* #t))
        (lambda () (dispatch-event ev))
        (lambda () (set! *in-event* #f))))
    (lambda (k id request)
      (when id
        (hashtable-set! *waiting* id k)
        (when request (%request request))))))

(define (dispatch-event ev)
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
    ((run-alone)                      ; hubert --run: a window for one command
     (run-command-event (cadr ev))
     (%request '(builtin quit)))
    ((builtin-ran)                    ; a key ran a built-in in Rust
     (note-command! (cadr ev) #f)
     (guarded 'after-command (lambda () (run-hook 'after-command (cadr ev)))))
    ((hook)                           ; something happened in the editor
     (guarded (cadr ev) (lambda () (apply run-hook (cdr ev)))))
    ((eval)
     (guarded 'eval (lambda () (primitive-eval (read (open-input-string (cadr ev)))))))
    (else (log-line "unknown event ~s" ev))))

(define (hubert-main-loop)
  (install-interrupt-handler!)
  (publish-keymaps!)
  (%request '(ready))
  (let loop ()
    (let ((ev (%next-event)))
      (unless (eq? (car ev) 'quit)
        (handle-event ev)
        (publish-keymaps!)
        (update-status-segments!)
        ;; Tell the dispatcher this event is finished (or suspended), so
        ;; keys queued behind it run. Nothing waits for the other two.
        (unless (memq (car ev) '(builtin-ran hook)) (%request '(done)))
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
(define* (edit-text path edits #:optional follow?)
  "Make EDITS, a list of (LINE COLUMN LINE COLUMN TEXT) from 0, in PATH: one
undo step where it is open, else in the file itself. FOLLOW? puts the
cursor after the first. Returns open, file, or what went wrong, a string."
  (await 'edit-text path edits follow?))
(define* (set-marks path marks #:optional new?)
  "Underline MARKS, a list of (LINE COLUMN LINE COLUMN SEVERITY) from 0, in
PATH where it is open; SEVERITY is 1 (error) to 4 (hint). NEW?: only if it
was just opened."
  (%request (list 'set-marks path marks new?)))
(define (set-clipboard! text) "Put TEXT on the system clipboard." (%request (list 'set-clipboard text)))
(define (run-detached program . args)
  "Start PROGRAM with ARGS (strings) and don't wait for it."
  (%request (cons* 'spawn program args)))

;;; ----- child processes and output buffers ---------------------------------

;; A child process talks in lines: each line it writes to stdout runs the
;; process-output hook with its id and the line; process-exit follows when
;; it ends. Nothing waits for it.
(define (process-start id program . args)
  "Start PROGRAM with ARGS (strings) under ID (a number)."
  (%request (cons* 'process-start id program args)))
(define (process-send id text)
  "Write TEXT to the stdin of process ID (add the newline yourself)."
  (%request (list 'process-send id text)))
(define (process-start-json id program . args)
  "Start PROGRAM with ARGS under ID as a JSON-RPC process (a language
server): each message it writes runs the process-output hook with the
message as data, objects as alists with symbol keys, arrays as vectors,
null as the symbol null."
  (%request (cons* 'process-start-json id program args)))
(define (process-send-json id message)
  "Send MESSAGE (data as process-start-json describes; write arrays as
vectors) to the JSON process ID."
  (%request (list 'process-send-json id message)))
(define (process-stop id)
  "Close the stdin of process ID and end it."
  (%request (list 'process-stop id)))

(define (output-buffer name . show)
  "Create the read-only output buffer NAME if needed; show it if SHOW is #t."
  (%request (list 'output-buffer name (and (pair? show) (car show)))))
(define (output-append name text)
  "Append TEXT to output buffer NAME (created if needed). A cursor at the
end moves along."
  (%request (list 'output-append name text)))

(define (output-type name file-name)
  "Show output buffer NAME as a file called FILE-NAME (\"page.md\") would
be: its language highlighted, its markup rendered if the render-markup
option has that extension. #f: plain text."
  (%request (list 'output-type name file-name)))

(define (output-columns name)
  "Show output buffer NAME in the code font, so that columns line up."
  (%request (list 'output-columns name)))

(define (output-clear name)
  "Empty output buffer NAME (created if needed); it is read-only again."
  (%request (list 'output-clear name)))

(define (output-input name)
  "Let you type in output buffer NAME after its text so far. That text is
protected; later output goes in above what you type."
  (%request (list 'output-input name)))
(define* (output-take-input name #:optional remove?)
  "Return what you typed in output buffer NAME and protect it too, or with
REMOVE? take it off the page."
  (await 'output-take-input name remove?))
(define (output-typed name)
  "What is typed below output buffer NAME's output: (TEXT CURSOR), CURSOR
being #f while the cursor is in the output; #f without such a buffer."
  (%query (list 'output-typed name)))
(define* (output-set-input name text #:optional (cursor (string-length text)))
  "Put TEXT in the place of what is typed there, the cursor at CURSOR."
  (%request (list 'output-set-input name text cursor)))
(define (output-folder name folder)
  "Say which FOLDER output buffer NAME is about: searches start there."
  (%request (list 'output-folder name folder)))

(define (output-edit name)
  "Make all of output buffer NAME editable as text (output-clear makes it
read-only again)."
  (%request (list 'output-edit name)))

(define (output-text name)
  "The whole text of output buffer NAME, or #f if there is none."
  (%query (list 'output-text name)))

;;; ----- editable pages -----------------------------------------------------

;; A page becomes text you edit, then apply, as the file browser's rename:
;; (edit-page! NAME APPLY) makes output buffer NAME editable with
;; page-edit-map as its keymap (Ctrl+S or Ctrl+Enter applies, Escape puts
;; the old text back). APPLY gets the old and the new lines and does the
;; work (and draws the page again); every text key and cursor works
;; meanwhile, so many lines change at once.
(define *page-edits* '())               ; ((name keymap old-text apply) ...)

(define (string-lines s)
  (let loop ((i 0) (start 0) (acc '()))
    (cond ((= i (string-length s)) (reverse (cons (substring s start) acc)))
          ((char=? (string-ref s i) #\newline) (loop (+ i 1) (+ i 1) (cons (substring s start i) acc)))
          (else (loop (+ i 1) start acc)))))

(define (edit-page! name apply)
  "Let you edit output buffer NAME as text; Ctrl+S calls (APPLY OLD-LINES
NEW-LINES), Escape puts the old text back."
  (let ((old (output-text name))
        (keymap (let ((e (assoc name *buffer-keymaps*))) (and e (cadr e)))))
    (when old
      (set! *page-edits* (cons (list name keymap old apply)
                               (remp (lambda (e) (string=? (car e) name)) *page-edits*)))
      (output-edit name)
      (set-buffer-keymap! name 'page-edit-map)
      (message "Editing: Ctrl+S applies, Escape puts it back"))))

(define (page-edit-here)
  (let* ((ctx (or (editor-context) '()))
         (n (assq 'name ctx)))
    (and n (assoc (cadr n) *page-edits*))))

(define (page-edit-end! e text)
  ;; Read-only again with TEXT and the page's own keymap.
  (let ((name (car e)))
    (set! *page-edits* (remq e *page-edits*))
    (set-buffer-keymap! name (cadr e))
    (output-clear name)
    (output-append name text)))

(define-command (page-edit-apply)
  "Apply the edits of this page."
  (let ((e (page-edit-here)))
    (when e
      (let ((new (output-text (car e))) (old (caddr e)) (apply-edits (cadddr e)))
        (page-edit-end! e new)
        (apply-edits (string-lines old) (string-lines new))))))

(define-command (page-edit-escape)
  "Drop extra cursors and the selection first; then put the page back as it
was."
  (let ((ctx (or (editor-context) '())))
    (if (or (assq 'selection ctx)
            (let ((l (assq 'cursor-lines ctx))) (and l (> (length (cdr l)) 1))))
        (collapse-selection)
        (let ((e (page-edit-here)))
          (when e
            (page-edit-end! e (caddr e))
            (message "Edits dropped"))))))

(define (window-id)
  "The number of the window of what Scheme handles now. A process belongs
to the window that started it."
  (%query '(window-id)))

(define (editor-context)
  "What you are looking at: an alist with (file path-or-#f), (name n),
(cursor line col), (line-text text) of the cursor's line, (cursor-lines (line text) ...)
for every line a cursor or selection is on, (selection text), (lines first last), (modified bool),
(buffers path-or-name ...); a file browser gives (folder path). Lines and
columns are 0-based."
  (%query '(editor-context)))

(define (cursor-lines)
  "The text of every line a cursor or selection is on, in order: what a
page's command acts on. Several cursors (Ctrl+Alt+Down) or a selection over
lines (Ctrl+L, Shift+Down) choose several, as marks do elsewhere."
  (let ((l (assq 'cursor-lines (or (editor-context) '()))))
    (if l (map cadr (cdr l)) '())))

;;; ----- proposals and the agent's cursor -----------------------------------

;; A proposal is an edit in the text and the undo history already, as one
;; step, marked until you answer it: the new text has the proposal face, the
;; old text shows struck through below it. Accepting drops the marks (one
;; undo then takes the change back); rejecting puts the old text back.

(define (propose path old new)
  "Replace OLD, which must occur once in file PATH, with NEW as a proposal.
PATH is opened behind your buffers if needed. Returns the proposal's
number (unique for this editor process), or a string saying why not."
  (await 'propose path old new))

(define (answer-proposal accept?)
  "Accept (ACCEPT? #t) or reject the proposal at or after the cursor.
Returns (path old proposed now accepted?), NOW being the text it held
(you may have changed it), or #f when there is none."
  (await 'answer-proposal accept?))

(define (answer-proposal-by-id id accept? . expected-before)
  "Answer only the live proposal numbered ID, in any window, without
switching buffers or saving. Returns (path old proposed now accepted?) or
#f if missing, ambiguous or stale. An optional string requires the whole
clean buffer before the proposal to match it, no other proposal, and no
intervening text changes, even ones since undone."
  (and (exact-integer? id) (<= 1 id (- (expt 2 63) 1))
       (or (null? expected-before)
           (and (null? (cdr expected-before)) (string? (car expected-before))))
       (apply await 'answer-proposal-by-id id accept? expected-before)))

(define (proposal-here?)
  "Whether the cursor is in a proposal."
  (%query '(proposal-here)))

(define (set-agent-cursor! path . pos)
  "Show the agent's cursor at char POS (default 0) of PATH's open buffer,
or nowhere with #f."
  (%request (if path (list 'agent-cursor path (if (pair? pos) (car pos) 0)) '(agent-cursor #f))))

;;; ----- dialogs ------------------------------------------------------------

(define* (ask message detail buttons #:optional careful?)
  "Show a dialog over the window and wait. BUTTONS is a list of labels; the
last one cancels (as does Escape). Returns the chosen index, #f for cancel.
With CAREFUL? the last button is the one Enter takes at first."
  (await 'confirm message detail buttons (and careful? #t)))

(define (confirm message . opt)
  "Ask a yes/no question in a dialog; #t if the answer was yes.
Optional: a detail line, and the label of the yes button."
  (let ((detail (if (pair? opt) (car opt) #f))
        (yes (if (and (pair? opt) (pair? (cdr opt))) (cadr opt) "OK")))
    (eqv? 0 (ask message detail (list yes "Cancel")))))

;;; ----- file operations ----------------------------------------------------

;; These run on a background thread in Rust; the calling command waits for
;; the result (other events go on meanwhile). A result says how many
;; succeeded, the errors, and the resulting paths.
(define (file-job op . args)
  (let ((r (apply await 'fs-job op args)))
    (run-hook 'files-changed
              (append (let flat ((a args)) (cond ((string? a) (list a)) ((pair? a) (append (flat (car a)) (flat (cdr a)))) (else '())))
                      (cadr (assq 'paths r))))
    r))
(define (copy-files paths dir) "Copy PATHS into folder DIR." (file-job 'copy paths dir))
(define (move-files paths dir) "Move PATHS into folder DIR." (file-job 'move paths dir))
(define (trash-files paths) "Move PATHS to the trash." (file-job 'trash paths))
(define (delete-files paths) "Delete PATHS permanently." (file-job 'delete paths))
(define (rename-files pairs) "Rename each (from to) in PAIRS." (file-job 'rename pairs))
(define (create-path dir name)
  "Create NAME in DIR: a folder if it ends with /, else an empty file."
  (file-job 'create dir name))
(define (job-done r) (cadr (assq 'done r)))
(define (job-errors r) (cadr (assq 'errors r)))
(define (job-paths r) (cadr (assq 'paths r)))

(define (join-strings strings sep)
  (if (null? strings) ""
      (fold-left (lambda (acc s) (string-append acc sep s)) (car strings) (cdr strings))))

(define (report-job verb r)
  "Show \"VERB N item(s)\" and the errors of file job result R."
  (let ((errors (job-errors r)))
    (if (null? errors)
        (message "~a ~a item(s)" verb (job-done r))
        (message "~a ~a item(s); failed: ~a" verb (job-done r) (join-strings errors "; ")))))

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
      (grep ROOT [literal] [LIMIT])  like ripgrep, live; literal: the
                                   whole term is one fixed string (rg -F);
                                   at most LIMIT hits (200000)
      (zoxide [GROUP])  (recent-dirs [GROUP])  (dirs (PATH ...) [GROUP])
      (recent-files)  (buffer-lines)  (buffers)
  'dedupe #t                       drop entries an earlier source had
  'groups (list title ...)         group titles
  'preview PROC                    called with an entry on Alt+. (default for
                                   Rust entries: visit it)
  'live #t                         call the preview as the selection moves
                                   (with the 'window style only for 'items)
  'initial N                       entry selected first
  'input #t                        no entries: return (input TEXT)
  'text STRING                     what the input starts with, selected
  'go-on #t                        not selected: the cursor is after it
  'free #t                         entries, but the typed text may be the
                                   answer: Enter with nothing matching, or
                                   Alt+Enter, returns (input TEXT)
  'layout 'bottom | 'floating      default: (option 'picker-layout)
  'preview-style 'editor | 'window | 'off
                                   default: (option 'picker-preview)
A Rust entry comes back as (file path [line col]), (dir path),
(char pos) or (buffer index); a Scheme entry as its value."
  (let* ((items (let ((i (memq 'items options))) (if i (list->vector (cadr i)) '#())))
         (layout (let ((l (memq 'layout options))) (if l (cadr l) (option 'picker-layout))))
         (pstyle (let ((p (memq 'preview-style options))) (if p (cadr p) (option 'picker-preview))))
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
                       ((memq (car o) '(layout preview-style)) (loop (cddr o) acc))
                       ;; The pane shows Rust entries; for those it replaces the
                       ;; live preview. Scheme entries keep theirs (but not 'off).
                       ((eq? (car o) 'live)
                        (loop (cddr o) (if (or (eq? pstyle 'editor)
                                               (and (memq 'items options) (not (eq? pstyle 'off))))
                                           (cons (cons 'live (cadr o)) acc)
                                           acc)))
                       (else (loop (cddr o) (cons (cons (car o) (cadr o)) acc))))))
         ;; Only entries from Rust fill the preview pane; without them there
         ;; would be an empty half.
         (pane (if (memq 'sources options) pstyle 'off))
         (spec (cons* (cons 'layout layout) (cons 'preview-style pane) spec))
         (id (next-id!)))
    (set! *waited* #t)
    (when preview (hashtable-set! *previews* id
                                  (lambda (r) (preview (resolve-pick r items)))))
    (resolve-pick (suspend id (list 'picker id (cons (cons 'prompt prompt) spec))) items)))

(define (resolve-pick r items)
  (cond ((not r) #f)
        ((and (pair? r) (eq? (car r) 'item)) (vector-ref (vector-ref items (cadr r)) 1))
        (else r)))

(define* (read-string prompt #:optional (text ""))
  "Ask for a line of text, TEXT to begin with; #f if cancelled."
  (let ((r (pick prompt 'input #t 'text text)))
    (and r (cadr r))))
