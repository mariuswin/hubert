;;; repl.scm: talk to the running Hubert in Scheme. The *repl* page does it
;;; inside the editor, `hubert --repl` from a terminal or a script (the
;;; socket is in app/src/windows.rs). Both evaluate in (guile-user), where
;;; the built-in Scheme and init.scm live, so a definition takes effect at
;;; once, also for the built-in code that calls it.
;;;
;;; What you type is an event like any other: it may open a picker and wait
;;; for you, and while it waits the editor goes on. Text an expression
;;; prints is shown when it ends.

(use-modules ((ice-9 pretty-print) #:select (pretty-print))
             ((ice-9 textual-ports) #:select (get-string-all))
             ((ice-9 session) #:select (apropos-internal))
             ((ice-9 regex) #:select (regexp-quote)))

;; SEND shows text, CLOSE ends the session. PROMPT is "" for a script.
;; PENDING is text not evaluated yet; BUSY a fresh pair while an expression
;; runs or waits, so a result that comes after you gave up is dropped.
(define-record-type repl-session
  (fields send close prompt (mutable pending) (mutable busy) (mutable ending?)))

(define (new-repl-session send close prompt)
  (make-repl-session send close prompt "" #f #f))

(define (repl-prompt! s) ((repl-session-send s) (repl-session-prompt s)))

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
          (else ",doc NAME      describe a command, option or procedure\n,apropos TEXT  names with TEXT in them\n,q             leave\nAnything else is evaluated.\n"))))

(define (repl-run! s)
  ;; Evaluate what is pending, one expression after the other.
  (unless (repl-session-busy s)
    (let* ((text (string-trim (repl-session-pending s)))
           (end (or (string-index text #\newline) (string-length text)))
           (rest-with (lambda (rest)
                        (repl-session-pending-set! s rest)
                        (if (string-null? (string-trim-both rest))
                            (repl-prompt! s))
                        (repl-run! s))))
      (cond
       ((string-null? text)
        (repl-session-pending-set! s "")
        (when (repl-session-ending? s) ((repl-session-close s))))
       ((char=? (string-ref text 0) #\,)
        (let ((line (string-trim-both (substring text 0 end))))
          (if (member line '(",q" ",quit"))
              (begin (repl-session-pending-set! s "")
                     ((repl-session-close s)))
              (begin ((repl-session-send s) (repl-help line))
                     (rest-with (substring text end))))))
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
            (let ((token (list #t)))
              (repl-session-pending-set! s (caddr r))
              (repl-session-busy-set! s token)
              (let ((shown (repl-evaluate (cadr r))))
                (when (eq? token (repl-session-busy s))
                  (repl-session-busy-set! s #f)
                  ((repl-session-send s) shown)
                  (rest-with (repl-session-pending s)))))))))))))

(define (repl-feed! s text)
  "Give session S more TEXT, which it evaluates as far as it is complete."
  (repl-session-pending-set! s (string-append (repl-session-pending s) text))
  (if (and (string-null? (string-trim-both (repl-session-pending s))) (not (repl-session-busy s)))
      (begin (repl-session-pending-set! s "") (repl-prompt! s))
      (repl-run! s)))

(define (repl-drop! s)
  ;; Give up: forget what is pending and what still waits.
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
