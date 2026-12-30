;;; repl.scm: talk to the running Hubert in Scheme. The *repl* page does it
;;; inside the editor, `hubert --repl` from a terminal or a script (the
;;; socket is in app/src/windows.rs). Both evaluate in (guile-user), where
;;; the built-in Scheme and init.scm live, so a definition takes effect at
;;; once, also for the built-in code that calls it.
;;;
;;; What you type is an event like any other: it may open a picker and wait
;;; for you, and while it waits the editor goes on. Text an expression
;;; prints is shown when it ends.
;;;
;;; `,to NAME` sends what follows to another running program instead (option
;;; repl-programs): each expression is an argument of a command, whose
;;; output is the answer.

(use-modules ((ice-9 pretty-print) #:select (pretty-print))
             ((ice-9 textual-ports) #:select (get-string-all))
             ((ice-9 session) #:select (apropos-internal))
             ((system vm program) #:select ((program? . compiled-procedure?) program-source source:file source:line))
             ((ice-9 regex) #:select (regexp-quote)))

;; SEND shows text, CLOSE ends the session. PROMPT is "" for a script.
;; PENDING is text not evaluated yet; BUSY a fresh pair while an expression
;; runs or waits, so a result that comes after you gave up is dropped.
;; PROGRAM is the entry of repl-programs it talks to, #f for Hubert.
(define-record-type repl-session
  (fields send close prompt (mutable pending) (mutable busy) (mutable ending?) (mutable program)))

(define (new-repl-session send close prompt)
  (make-repl-session send close prompt "" #f #f #f))

(define (repl-prompt! s)
  (let ((prompt (repl-session-prompt s)) (program (repl-session-program s)))
    ((repl-session-send s)
     (if (and program (not (string-null? prompt)))
         (string-append (car program) "> ")
         prompt))))

(define (repl-read text)
  ;; What TEXT starts with: (form DATUM REST), (error MESSAGE), or
  ;; incomplete, or nothing.
  (let ((port (open-input-string text)))
    (with-exception-handler
     (lambda (c)
       (if (eof-object? (peek-char port))
           'incomplete
           (list 'error (condition->string c))))
     (lambda ()
       (let ((x (read port)))
         (if (eof-object? x) 'nothing (list 'form x (get-string-all port)))))
     #:unwind? #t)))

(define (repl-value->text v)
  (if (unspecified? v) "" (call-with-output-string (lambda (p) (pretty-print v p)))))

(define (repl-evaluate form)
  ;; The text to show for FORM: what it printed, then its values or error.
  (let* ((port (open-output-string))
         (shown (with-exception-handler
                 (lambda (c) (if (interrupted? c) "Stopped\n" (string-append (condition->string c) "\n")))
                 (lambda ()
                   (parameterize ((current-output-port port) (current-error-port port))
                     (call-with-values (lambda () (primitive-eval form))
                       (lambda vs (string-concatenate (map repl-value->text vs))))))
                 #:unwind? #t))
         (printed (get-output-string port)))
    (string-append printed
                   (if (or (string=? printed "") (string-suffix? "\n" printed)) "" "\n")
                   shown)))

;;; ----- other programs ------------------------------------------------------

(define-option repl-programs '()
  "Other running programs the REPL can talk to with ,to NAME: a list of
(NAME PROGRAM ARG ...), strings. PROGRAM is run with one expression as its
last argument and prints the answer.")

(define repl-calls '())                 ; (process id . procedure of text)
(define repl-output '())                ; (process id . lines, newest first)
(define repl-next-process 0)

(define (repl-ask! program text receive)
  "Run PROGRAM, an entry of repl-programs, on TEXT and call RECEIVE with
what it prints. The process's id."
  (let ((id (+ 4800 repl-next-process)))
    (set! repl-next-process (modulo (+ repl-next-process 1) 100))
    (set! repl-calls (assv-set! repl-calls id receive))
    (set! repl-output (assv-set! repl-output id '()))
    (apply process-start id "sh" "-c" "exec \"$@\" 2>&1" "sh"
           (append (cdr program) (list text)))
    id))

(add-hook! 'process-output
  (lambda (id line)
    (when (assv id repl-calls)
      (set! repl-output
            (assv-set! repl-output id (cons line (or (assv-ref repl-output id) '())))))))

(add-hook! 'process-exit
  (lambda (id code)
    (let ((receive (assv-ref repl-calls id))
          (lines (reverse (or (assv-ref repl-output id) '()))))
      (when receive
        (set! repl-calls (assv-remove! repl-calls id))
        (set! repl-output (assv-remove! repl-output id))
        (receive (string-concatenate (map (lambda (l) (string-append l "\n")) lines)))))))

(define (repl-to-names) (cons "hubert" (map car (option 'repl-programs))))

(define (repl-turn-to! s name)
  ;; What to say about it.
  (let ((program (assoc name (option 'repl-programs))))
    (cond ((or program (equal? name "hubert"))
           (repl-session-program-set! s program)
           "")
          (else (format "There is ~a\n" (string-join (repl-to-names) ", "))))))

;;; ----- commands with a comma -----------------------------------------------

(define (definition-at text line)
  "The top-level form of TEXT that its line LINE (from 0) is in, or #f."
  (let* ((lines (list->vector (string-split text #\newline)))
         (start (let up ((n (min line (- (vector-length lines) 1))))
                  (if (or (<= n 0) (string-prefix? "(" (vector-ref lines n))) (max n 0) (up (- n 1)))))
         (rest (string-join (list-tail (vector->list lines) start) "\n"))
         (port (open-input-string rest)))
    (false-if-exception
     (begin (read port)
            (string-append (substring rest 0 (- (string-length rest) (string-length (get-string-all port))))
                           "\n")))))

;; What you defined at the prompt: name -> (value . text).
(define repl-definitions (make-eq-hashtable))

(define (global-value name)
  "The value of the top-level variable NAME, or #f."
  (let ((v (module-variable (current-module) name)))
    (and v (variable-bound? v) (variable-ref v))))

(define (repl-remember! form text)
  (when (and (pair? form) (pair? (cdr form))
             (string-prefix? "define" (format "~a" (car form))))
    (let ((name (let inner ((x (cadr form))) (if (pair? x) (inner (car x)) x))))
      (when (symbol? name)
        (hashtable-set! repl-definitions name
                        (cons (global-value name) (string-trim-both text)))))))

(define (init-file)
  (string-append (or (getenv "XDG_CONFIG_HOME") (string-append (home-directory) "/.config"))
                 "/hubert/init.scm"))

(define (line-defining name text)
  "The line (from 0) of TEXT where NAME is defined last, or #f."
  (let ((start (make-regexp (string-append "^\\(define[^ ]* \\(*" (regexp-quote (symbol->string name))
                                           "([ )]|$)"))))
    (let next ((lines (string-split text #\newline)) (n 0) (found #f))
      (if (null? lines)
          found
          (next (cdr lines) (+ n 1) (if (regexp-exec start (car lines)) n found))))))

(define (definition-of name)
  "Where NAME is defined and how, as text, or #f."
  (define (read-file path) (call-with-input-file path get-string-all #:encoding "UTF-8"))
  (define (show path text line)
    (let ((form (and line (definition-at text line))))
      (and form (format ";; ~a:~a~%~a" path (+ line 1) form))))
  (let* ((value (global-value name))
         (typed (hashtable-ref repl-definitions name #f))
         (source (and (compiled-procedure? value) (program-source value 0)))
         ;; Code that is not compiled seems to come from the evaluator.
         (file (let ((f (and source (source:file source))))
                 (and f (not (string-suffix? "ice-9/eval.scm" f)) f)))
         ;; The built-in files were elsewhere when they were compiled.
         (built-in (and file (%query (list 'builtin-source file)))))
    (cond ((and typed (eq? (car typed) value))
           (string-append ";; defined here\n" (cdr typed) "\n"))
          ((string? built-in) (show (basename file) built-in (source:line source)))
          ((and file (if (string-prefix? "/" file) file (search-path %load-path file)))
           => (lambda (path)
                (and (file-exists? path) (show path (read-file path) (source:line source)))))
          ;; init.scm is not compiled: look for the name.
          ((file-exists? (init-file))
           (let ((text (read-file (init-file))))
             (show (init-file) text (line-defining name text))))
          (else #f))))

(define (repl-help line)
  ;; The answer to a line starting with a comma.
  (let* ((words (string-tokenize line))
         (arg (and (pair? (cdr words)) (cadr words))))
    (cond ((and arg (string=? (car words) ",doc"))
           (let* ((name (string->symbol arg))
                  (c (find-command name))
                  (o (hashtable-ref *options* name #f))
                  (v (module-variable (current-module) name))
                  (value (and v (variable-bound? v) (variable-ref v))))
             (string-append
              (cond (c (command-doc c))
                    (o (format "~a~%Now: ~s" (opt-doc o) (opt-value o)))
                    ((and (procedure? value) (procedure-documentation value)) => values)
                    (v (format "~s, without a description" value))
                    (else (format "Nothing is called ~a" arg)))
              "\n")))
          ((and arg (string=? (car words) ",apropos"))
           (let ((names (sort (map symbol->string (apropos-internal (regexp-quote arg))) string<?)))
             (string-append (if (null? names) "Nothing found" (string-join names "\n")) "\n")))
          ((and arg (string=? (car words) ",source"))
           (let ((name (string->symbol arg)))
             (cond ((definition-of name) => values)
                   ((module-variable (current-module) name) (format "No source is known for ~a~%" arg))
                   (else (format "Nothing is called ~a~%" arg)))))
          (else
           (string-append
            ",doc NAME      describe a command, option or procedure\n"
            ",source NAME   show how a procedure is defined\n"
            ",apropos TEXT  names with TEXT in them\n"
            (if (null? (option 'repl-programs))
                ""
                (format ",to NAME       talk to ~a\n" (string-join (repl-to-names) ", ")))
            ",q             leave\nAnything else is evaluated.\n")))))

(define (repl-command s line)
  ;; LINE starts with a comma: do it and return what to show, or #f when it
  ;; is for the program S talks to.
  (let ((words (string-tokenize line)))
    (cond ((string=? (car words) ",to")
           (repl-turn-to! s (if (pair? (cdr words)) (cadr words) "")))
          ((or (not (repl-session-program s))
               (not (member (car words) '(",doc" ",source" ",apropos"))))
           (repl-help line))
          (else #f))))

(define (repl-run! s)
  ;; Evaluate what is pending, one expression after the other.
  (unless (repl-session-busy s)
    (let* ((text (string-trim (repl-session-pending s)))
           (end (or (string-index text #\newline) (string-length text)))
           (rest-with (lambda (rest)
                        (repl-session-pending-set! s rest)
                        (if (string-null? (string-trim-both rest))
                            (repl-prompt! s))
                        (repl-run! s)))
           ;; RUN gets a procedure to give the answer to, now or later.
           (evaluate (lambda (rest run)
                       (let ((token (list #t)))
                         (repl-session-pending-set! s rest)
                         (repl-session-busy-set! s token)
                         (run (lambda (shown)
                                (when (eq? token (repl-session-busy s))
                                  (repl-session-busy-set! s #f)
                                  ((repl-session-send s) shown)
                                  (rest-with (repl-session-pending s))))
                              token))))
           (ask (lambda (text)
                  (lambda (answer token)
                    ;; repl-drop! stops the process it finds in the token.
                    (set-cdr! token (repl-ask! (repl-session-program s) text answer))))))
      (cond
       ((string-null? text)
        (repl-session-pending-set! s "")
        (when (repl-session-ending? s) ((repl-session-close s))))
       ((char=? (string-ref text 0) #\,)
        (let ((line (string-trim-both (substring text 0 end))))
          (if (member line '(",q" ",quit"))
              (begin (repl-session-pending-set! s "")
                     ((repl-session-close s)))
              (let ((shown (repl-command s line)))
                (cond (shown ((repl-session-send s) shown)
                             (rest-with (substring text end)))
                      (else (evaluate (substring text end) (ask line))))))))
       (else
        (let ((r (repl-read text)))
          (cond
           ((eq? r 'nothing) (rest-with "")) ; a comment
           ((eq? r 'incomplete)
            (when (repl-session-ending? s)
              ((repl-session-send s) "The last expression is not finished\n")
              (rest-with "")))
           ((eq? (car r) 'error)
            ((repl-session-send s) (string-append (cadr r) "\n"))
            (rest-with ""))
           (else
            (let* ((rest (caddr r))
                   (form (substring text 0 (- (string-length text) (string-length rest)))))
              (evaluate rest
                        (if (repl-session-program s)
                            (ask form)
                            (lambda (answer token)
                              (let ((shown (repl-evaluate (cadr r))))
                                (repl-remember! (cadr r) form)
                                (answer shown))))))))))))))

(define (repl-feed! s text)
  "Give session S more TEXT, which it evaluates as far as it is complete."
  (repl-session-pending-set! s (string-append (repl-session-pending s) text))
  (if (and (string-null? (string-trim-both (repl-session-pending s))) (not (repl-session-busy s)))
      (begin (repl-session-pending-set! s "") (repl-prompt! s))
      (repl-run! s)))

(define (repl-drop! s)
  ;; Give up: forget what is pending and what still waits.
  (let ((busy (repl-session-busy s)))
    (when (and busy (integer? (cdr busy))) (process-stop (cdr busy))))
  (repl-session-pending-set! s "")
  (repl-session-busy-set! s #f)
  ((repl-session-send s) "\n")
  (repl-prompt! s))

;;; ----- from outside: hubert --repl ----------------------------------------

(define *repl-sessions* (make-eqv-hashtable)) ; connection -> session

(add-hook! 'repl-input
  ;; INPUT: open or script (a new connection), a line, stop (Ctrl+C) or
  ;; end (no more input).
  (lambda (id input)
    (case input
      ((open script)
       (let ((s (new-repl-session
                 (lambda (text) (%request (list 'repl-send id text)))
                 (lambda ()
                   (hashtable-delete! *repl-sessions* id)
                   (%request (list 'repl-close id)))
                 (if (eq? input 'open) "hubert> " ""))))
         (hashtable-set! *repl-sessions* id s)
         (when (eq? input 'open)
           ((repl-session-send s) "Hubert, in Guile. ,help lists the few commands; Ctrl+D leaves.\n"))
         (repl-prompt! s)))
      (else
       (let ((s (hashtable-ref *repl-sessions* id #f)))
         (when s
           (case input
             ((stop) (repl-drop! s))
             ((end) (repl-session-ending?-set! s #t) (repl-run! s))
             (else (repl-feed! s (string-append input "\n"))))))))))

;;; ----- inside: the *repl* page --------------------------------------------

(define repl-buffer "*repl*")
(define repl-history '())               ; newest first

(define repl-page
  (new-repl-session (lambda (text) (output-append repl-buffer text))
                    (lambda () (repl-drop! repl-page))
                    "> "))
(define repl-page-open? #f)

(define-command (repl)
  "Turn to the *repl* page: write Scheme after the prompt and Enter
evaluates it in the running Hubert (Shift+Enter: a new line)."
  (output-buffer repl-buffer)
  (unless repl-page-open?
    (set! repl-page-open? #t)
    (output-type repl-buffer "repl.scm")
    (output-append repl-buffer ";; ,help lists the few commands\n")
    (output-input repl-buffer)
    (repl-prompt! repl-page))
  (output-buffer repl-buffer #t)
  (goto-char 1000000000))

(define-command (repl-to)
  "Pick which running program the *repl* page talks to (option
repl-programs); ,to NAME there does the same."
  (let ((name (pick "Talk to" 'mode 'orderless
                    'items (map (lambda (n) (candidate n n)) (repl-to-names)))))
    (when name
      (repl)
      (output-take-input repl-buffer)
      (repl-turn-to! repl-page name)
      (repl-drop! repl-page))))

(define-command (repl-enter)
  "Enter on the *repl* page: evaluate what you wrote once it is a whole
expression."
  (let ((text (output-take-input repl-buffer)))
    (output-append repl-buffer "\n")
    (unless (string-null? (string-trim-both text))
      (set! repl-history (cons text (delete text repl-history))))
    (repl-feed! repl-page (string-append text "\n"))))

(define-command (repl-stop-or-copy)
  "Ctrl+C on the *repl* page: copy the selection if there is one, else drop
the unfinished expression, or one that waits for something."
  (let ((sel (assq 'selection (editor-context))))
    (if (and sel (string? (cadr sel)) (not (string=? (cadr sel) "")))
        (copy)
        (repl-drop! repl-page))))

(define-command (repl-history-pick)
  "Pick an earlier expression of the *repl* page and put it after the prompt."
  (if (null? repl-history)
      (message "REPL: nothing evaluated yet")
      (let ((c (pick "Expression" 'mode 'orderless 'items (map (lambda (c) (candidate c c)) repl-history))))
        (when c (goto-char 1000000000) (insert c)))))

(define-keymap repl-map)
(bind-all! repl-map
  "Enter" 'repl-enter
  "Ctrl+KeyC" 'repl-stop-or-copy
  "Ctrl+KeyR" 'repl-history-pick)
(set-buffer-keymap! repl-buffer 'repl-map)

(bind! global-map "Alt+KeyR" 'repl)
