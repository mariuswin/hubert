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
;;; output is the answer. `(in 'NAME EXPRESSION ...)` does it inside an
;;; expression, and gives you the value.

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
what it printed and its exit code (#f: it was stopped). The process's id."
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
        (receive (string-concatenate (map (lambda (l) (string-append l "\n")) lines)) code)))))

(define (repl-to-names) (cons "hubert" (map car (option 'repl-programs))))

(define (repl-turn-to! s name)
  ;; What to say about it.
  (let ((program (assoc name (option 'repl-programs))))
    (cond ((or program (equal? name "hubert"))
           (repl-session-program-set! s program)
           "")
          (else (format "There is ~a\n" (string-join (repl-to-names) ", "))))))

;;; ----- values from other programs --------------------------------------------

;; The expression of the REPL that is being evaluated: its session's BUSY
;; pair, whose cdr is the process to stop when you give up.
(define repl-current (make-parameter #f))

(define (remote-form form)
  ;; Evaluates FORM there and prints (hubert-value ok|error PRINTED VALUE
  ;; ...), each value as data: what is none (a window, a procedure) as the
  ;; text it is written as.
  `(let* ((out (open-output-string))
          (left 100000)                 ; pairs, so that a circle ends
          (data (lambda (v)
                  (let walk ((v v))
                    (set! left (- left 1))
                    (when (negative? left) (error "in: the value is too large, or a circle"))
                    (cond ((pair? v)
                           (let loop ((v v) (done '()))
                             (set! left (- left 1))
                             (when (negative? left) (error "in: the value is too large, or a circle"))
                             (if (pair? v)
                                 (loop (cdr v) (cons (walk (car v)) done))
                                 ((@ (srfi srfi-1) append-reverse) done (if (null? v) '() (walk v))))))
                          ((vector? v)
                           (list->vector (map walk (vector->list v))))
                          ((or (null? v) (boolean? v) (number? v) (string? v) (symbol? v)
                               (char? v) (keyword? v))
                           v)
                          (else (object->string v))))))
          (answer
           (with-exception-handler
            (lambda (e)
              (list 'error (get-output-string out)
                    (call-with-output-string
                     (lambda (p) (print-exception p #f (exception-kind e) (exception-args e))))))
            (lambda ()
              (call-with-values
                  (lambda () (parameterize ((current-output-port out)) (primitive-eval ',form)))
                (lambda vs
                  (let ((vs (map data (filter (lambda (v) (not (unspecified? v))) vs))))
                    (cons* 'ok (get-output-string out) vs)))))
            #:unwind? #t)))
     (write (cons 'hubert-value answer))
     (newline)))

;; The parameter travels with the suspended continuation, not with events
;; handled while it waits. Never evaluate editor Scheme on a worker thread.
(define run-scheme-active? (make-parameter #f))
(define-option run-scheme-timeout 30
  "Seconds to wait for each child of run-scheme.")
(define run-scheme-waits '())           ; (window . cancel), newest first

(define-command (cancel-run-scheme)
  "Stop the most recent run-scheme child still waiting in this window."
  (let ((cancel (assv-ref run-scheme-waits (window-id))))
    (if cancel (cancel) (message "No run-scheme child waiting here"))))

(define* (run-scheme-child argv #:optional merge-errors?)
  ;; Both exits arrive as ordinary events. Use fresh negative ids so a
  ;; late exit (including a stopped timer) cannot answer another call.
  (let* ((window (window-id)) (wait (next-id!))
         (child (- wait)) (timer (- (next-id!)))
         (seconds (option 'run-scheme-timeout))
         (failure #f)
         (stop (lambda (reason)
                 (unless failure
                   (set! failure reason)
                   (process-stop child))))
         (entry (cons window (lambda () (stop "child cancelled")))))
    (unless (and (every string? argv) (real? seconds) (finite? seconds) (positive? seconds))
      (error 'run-scheme "Expected string arguments and a positive timeout"))
    (set! run-scheme-waits (cons entry run-scheme-waits))
    (set! repl-calls
          (acons timer (lambda (_ code)
                         (stop (if (eqv? code 0) "child timed out" "child timer failed")))
                 (acons child
                        (lambda (output code)
                          ;; Only answer after process-exit (the child was reaped).
                          (set! run-scheme-waits (delq! entry run-scheme-waits))
                          (set! repl-calls (assv-remove! repl-calls timer))
                          (process-stop timer)
                          (unless failure (process-stop child)) ; release the completed handle
                          (later window
                            (lambda () (resume-waiting wait (cons output code)))))
                        repl-calls)))
    (apply process-start child "sh" "-c"
           (if merge-errors? "exec \"$@\" </dev/null 2>&1" "exec \"$@\" </dev/null") "sh" argv)
    (process-start timer "sleep" (number->string (exact->inexact seconds)))
    (set! *waited* #t)
    (let ((result (suspend wait #f)))
      (when failure (error 'run-scheme failure))
      (unless (cdr result) (error 'run-scheme "child failed to start or was killed"))
      result)))

(define (evaluate-in part form)
  "Evaluate FORM in the running program PART (a name in repl-programs, or
hubert) and return its value; waits for it, so only a command or the REPL
can call it. Data (numbers, strings, lists, ...) comes back as it is,
anything else as the text it is written as."
  (let* ((name (format "~a" part))
         (program (assoc name (option 'repl-programs))))
    (cond
     ((string=? name "hubert") (primitive-eval form))
     ((not program) (error 'in (format "there is ~a, not" (string-join (repl-to-names) ", ")) name))
     (else
      (let* ((text (format "~s" (remote-form form)))
             (output (if (run-scheme-active?)
                         (car (run-scheme-child (append (cdr program) (list text)) #t))
                         (repl-wait program text)))
             (answer (false-if-exception (call-with-input-string output read))))
        (if (and (pair? answer) (eq? (car answer) 'hubert-value))
            (begin
              (display (caddr answer))
              (if (eq? (cadr answer) 'ok)
                  (apply values (if (null? (cdddr answer)) (list (if #f #f)) (cdddr answer)))
                  (error (string->symbol name) (string-trim-right (cadddr answer)))))
            ;; Not running, or stopped by its time limit.
            (error (string->symbol name) (string-trim-both output))))))))

(define (repl-wait program text)
  (let* ((id (next-id!))
         (window (window-id))
         (expression (repl-current))
         (process
          (repl-ask! program text
                     (lambda (output code)
                       (if (or code (not expression))
                           (later window (lambda () (resume-waiting id output)))
                           ;; You gave up: the rest never runs.
                           (hashtable-delete! *waiting* id))))))
    (when expression (set-cdr! expression process))
    (set! *waited* #t)
    (let ((output (suspend id #f)))
      (when expression (set-cdr! expression #t))
      output)))

;; (in 'page (length (all-pages))): like quasiquote, so ,X is the value of
;; X here: (in 'page (open-page (current-page) ,url)).
(define-syntax in
  (syntax-rules ()
    ((_ part form ...) (evaluate-in part (quasiquote (begin form ...))))))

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
                (format ",to NAME       talk to ~a\n(in 'NAME EXPRESSION)  its value there, in an expression here\n"
                        (string-join (repl-to-names) ", ")))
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
                    (set-cdr! token (repl-ask! (repl-session-program s) text
                                               (lambda (output code) (answer output))))))))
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
                              (let ((shown (parameterize ((repl-current token))
                                             (repl-evaluate (cadr r)))))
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

;;; ----- for the agent --------------------------------------------------------

(define (agent-shown text)
  (if (> (string-length text) eval-result-limit)
      (string-append (substring text 0 eval-result-limit)
                     (format "~%[cut off; ~a characters in all]" (string-length text)))
      text))

(define (agent-part! part)
  (unless (member part (repl-to-names))
    (error 'part (format "there is ~a, not" (string-join (repl-to-names) ", ")) part)))

(define (remote-text part line)
  ;; What PART prints for LINE, a comma command.
  (let ((id (next-id!)) (window (window-id)))
    (repl-ask! (assoc part (option 'repl-programs)) line
               (lambda (output code) (later window (lambda () (resume-waiting id output)))))
    (set! *waited* #t)
    (suspend id #f)))

(define-command (look-up-scheme part what name)
  "Look at the running programs of this desktop, which are written in Guile. PART is hubert, or another program the user has set up (on Schemium: gliver, the window manager; page, the browser; services, their Shepherd). WHAT is apropos (names that contain NAME), doc (what the procedure or command NAME does) or source (how it is defined). Values of variables are not shown. Use it before run-scheme, so that you call what exists."
  #:ai 'free
  (agent-part! part)
  (when (or (string-null? name) (string-any char-whitespace? name))
    (error 'look-up-scheme "NAME is one name" name))
  (unless (member what '("apropos" "doc" "source"))
    (error 'look-up-scheme "WHAT is apropos, doc or source, not" what))
  (let ((symbol (string->symbol name))
        (line (format ",~a ~a" what name)))
    (agent-shown
     (cond
      ((and (string=? part "hubert")
            (or (string=? what "apropos") (find-command symbol) (procedure? (global-value symbol))))
       (repl-help line))
      ;; A variable may hold something private.
      ((and (not (string=? part "hubert"))
            (or (string=? what "apropos")
                (eq? #t (evaluate-in part `(let ((v (module-variable (current-module) ',symbol)))
                                             (and v (variable-bound? v) (procedure? (variable-ref v))))))))
       (remote-text part line))
      (else (format "~a is not a procedure in ~a" name part))))))

;; Local bindings in guile-user only. Outside an approved run-scheme use
;; Guile's own procedures, including for events during a suspended call.
(define (system* program . args)
  (if (run-scheme-active?)
      (let ((result (run-scheme-child (cons program args))))
        (display (car result))
        (ash (cdr result) 8))
      (apply (@ (guile) system*) program args)))

(define (system . args)
  (if (and (run-scheme-active?) (pair? args))
      (apply system* "sh" "-c" args)
      (apply (@ (guile) system) args)))

;; Raw pids have no Hubert process handle for cancellation or reaping.
(define (spawn . args)
  (if (run-scheme-active?) (error 'run-scheme "use system* instead of spawn")
      (apply (@ (guile) spawn) args)))

(define (waitpid . args)
  (if (run-scheme-active?) (error 'run-scheme "cannot wait on an unmanaged pid")
      (apply (@ (guile) waitpid) args)))

;; The line process API supports buffered text input, not interactive pipes.
(define run-scheme-ports (make-weak-key-hash-table))
(define (open-pipe* mode program . args)
  (if (run-scheme-active?)
      (begin
        (unless (equal? mode OPEN_READ) (error 'run-scheme "only read pipes supported"))
        (let* ((result (run-scheme-child (cons program args)))
               (port (open-input-string (car result))))
          (hashq-set! run-scheme-ports port (ash (cdr result) 8))
          port))
      (apply (@ (ice-9 popen) open-pipe*) mode program args)))

(define (open-pipe command mode)
  (if (run-scheme-active?) (open-pipe* mode "sh" "-c" command)
      ((@ (ice-9 popen) open-pipe) command mode)))

(define (open-input-pipe command)
  (if (run-scheme-active?) (open-pipe command OPEN_READ)
      ((@ (ice-9 popen) open-input-pipe) command)))

(define (open-output-pipe command)
  (if (run-scheme-active?) (error 'run-scheme "only read pipes supported")
      ((@ (ice-9 popen) open-output-pipe) command)))

(define (close-pipe port)
  (let ((status (hashq-ref run-scheme-ports port)))
    (cond (status (hashq-remove! run-scheme-ports port) (close-port port) status)
          ((run-scheme-active?) (error 'run-scheme "cannot wait on an unmanaged pipe"))
          (else ((@ (ice-9 popen) close-pipe) port)))))

(define-command (run-scheme part code)
  "Evaluate CODE, Guile expressions, in the running program PART (see look-up-scheme) with all its rights, and return what it prints and its values. The user sees CODE and must agree each time, so keep it short and readable, and say first what it is for. For child commands in Hubert use system* or open-pipe* with OPEN_READ (buffered text, per-child timeout). Look names up instead of guessing. Definitions last until PART ends; to keep one, propose an edit of its init.scm. To search the user's things use eval-scheme, which asks nothing."
  #:ai 'ask
  (agent-part! part)
  (agent-shown
   (let* ((port (open-output-string))
          (forms (call-with-input-string code
                   (lambda (p) (let loop ((forms '()))
                                 (let ((x (read p)))
                                   (if (eof-object? x) (reverse forms) (loop (cons x forms))))))))
          (values-text
           (parameterize ((current-output-port port) (run-scheme-active? #t))
             (call-with-values (lambda () (evaluate-in part `(begin ,@forms)))
               (lambda vs (string-concatenate (map repl-value->text vs))))))
          (all (string-append (get-output-string port) values-text)))
     (if (string-null? all) "done" all))))
