;;; ai.scm: what the agent may do. Commands are its tools.
;;;
;;; A command with #:ai 'free or 'ask is a tool: its name, arguments and
;;; docstring go to the model as they are. Without #:ai it is 'never and
;;; the agent does not know it exists. Hubert checks every call itself
;;; (ai-call): an unknown or 'never command gets the same answer as one that
;;; does not exist, 'ask shows you the real call first.
;;;
;;; Two tools are built in: eval-scheme (short Guile programs in Guile's
;;; sandbox, with q and the record accessors) and read-file (a buffer with
;;; your unsaved text, or a file).

(use-modules ((ice-9 sandbox) #:select (eval-in-sandbox all-pure-bindings make-sandbox-module))
             ((ice-9 rdelim) #:select (read-line)))

(define (ai-tools)
  "The tools the agent may call, sorted by name (a fixed order, so the
model's prompt cache keeps working): a list of (name doc (param ...))."
  (map (lambda (c) (list (symbol->string (command-name c)) (command-doc c)
                         (map symbol->string (command-params c))))
       (filter (lambda (c) (memq (command-ai c) '(free ask))) (all-commands))))

(define (ai-describe-call name args)
  ;; The real call, for the confirmation: every argument in full.
  (if (null? args)
      (format "~a" name)
      (format "~a~{~%  ~a = ~s~}" name
              (apply append (map (lambda (a) (list (car a) (cdr a))) args)))))

(define (result->text v)
  (cond ((string? v) v)
        ((unspecified? v) "done")
        (else (call-with-output-string (lambda (p) (write v p))))))

(define (ai-call name args)
  "Run command NAME (a string) for the agent with ARGS, an alist of
(param . string). Returns (ok . text) or (error . text). May wait for your
answer when the command is 'ask."
  (let* ((c (find-command (string->symbol name)))
         (ai (and c (command-ai c))))
    (if (not (memq ai '(free ask)))
        (cons 'error (format "There is no tool named ~a." name))
        (let ((missing (filter (lambda (p) (not (assoc (symbol->string p) args))) (command-params c))))
          (cond
           ((pair? missing)
            (cons 'error (format "~a needs ~{~a~^, ~}." name missing)))
           ((and (eq? ai 'ask)
                 (not (confirm "The agent wants to run a command"
                               (ai-describe-call name
                                                 (map (lambda (p) (cons p (cdr (assoc (symbol->string p) args))))
                                                      (command-params c)))
                               "Run")))
            (cons 'error "The user declined."))
           (else
            (with-exception-handler
             (lambda (e) (cons 'error (condition->string e)))
             (lambda ()
               (cons 'ok (result->text
                          (parameterize ((agent-call? #t))
                            (apply (command-proc c)
                                   (map (lambda (p) (cdr (assoc (symbol->string p) args)))
                                        (command-params c)))))))
             #:unwind? #t)))))))

;;; ----- eval-scheme --------------------------------------------------------

;; What a program sees besides Guile's pure procedures: q and its clauses,
;; the record accessors, and the names of the kinds. Nothing that writes,
;; opens a file or reaches the editor.
(define (eval-module)
  ;; A fresh module per program, so one cannot leave anything for the next.
  (let ((m (make-sandbox-module all-pure-bindings)))
    (for-each (lambda (e) (module-define! m (car e) (cdr e)))
              `((q . ,q) (field . ,field) (since . ,since) (before . ,before)
                (sort-by . ,sort-by) (limit . ,limit) (title . ,title) (tags . ,tags)
                (changed . ,changed) (record-path . ,record-path)
                (record-ref . ,record-ref) (kinds . ,kinds)))
    m))

(define eval-time-limit 5)              ; seconds
(define eval-allocation-limit #e50e6)  ; bytes
(define eval-result-limit 20000)        ; characters

(define-command (eval-scheme code)
  "Evaluate CODE, one Guile expression, in a sandbox and return its value. It sees Guile's pure procedures and q, which searches your things: (q 'note \"word\" (field 'tags \"guix\") (since \"30d\") (sort-by 'changed >) (limit 10)) returns records, alists with kind, path and fields; (kinds) lists the kinds; title, tags, changed, record-path and (record-ref r 'field) read a record. Example: (map title (q 'note \"picker\")). Limits: 5 seconds, 50 MB."
  #:ai 'free
  (let* ((exp (with-exception-handler
               (lambda (e) (error 'eval-scheme "cannot read the code" (condition->string e)))
               (lambda () (read (open-input-string code)))
               #:unwind? #t))
         (v (parameterize ((agent-call? #t))
              (eval-in-sandbox exp #:time-limit eval-time-limit
                               #:allocation-limit eval-allocation-limit
                               #:module (eval-module))))
         (text (result->text v)))
    (if (> (string-length text) eval-result-limit)
        (string-append (substring text 0 eval-result-limit)
                       (format "~%[cut off; ~a characters in all]" (string-length text)))
        text)))

;;; ----- read-file ----------------------------------------------------------

(define (buffer-text path)
  "The text of the open buffer for PATH, with unsaved changes, or #f."
  (%query (list 'buffer-text path)))

(define-command (read-file path)
  "Read the text file PATH (absolute, or relative to the current folder; ~ for home). An open buffer is read with your unsaved changes."
  #:ai 'free
  (let* ((p (expand-home path))
         (p (if (and (> (string-length p) 0) (char=? (string-ref p 0) #\/))
                p
                (string-append (current-directory*) "/" p))))
    (when (secret-path? p)
      (error 'read-file "not available" path))
    (or (buffer-text p)
        (if (file-exists? p)
            (call-with-input-file p get-string-all*)
            (error 'read-file "no such file" path)))))
