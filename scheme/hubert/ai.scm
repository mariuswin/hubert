;;; ai.scm: what the agent may do. Commands are its tools.
;;;
;;; A command with #:ai 'free or 'ask is a tool: its name, arguments and
;;; docstring go to the model as they are. Without #:ai it is 'never and
;;; the agent does not know it exists. Hubert checks every call itself
;;; (ai-call): an unknown or 'never command gets the same answer as one that
;;; does not exist, 'ask shows you the real call first.
;;;
;;; Three tools are built in: eval-scheme (short Guile programs in Guile's
;;; sandbox, with q and the record accessors), read-file (a buffer with
;;; your unsaved text, or a file) and propose-edit (an edit you accept or
;;; reject; see propose in core.scm).

(use-modules ((ice-9 sandbox) #:select (eval-in-sandbox all-pure-bindings make-sandbox-module))
             ((ice-9 rdelim) #:select (read-line)))

(define (ai-tools)
  "The tools the agent may call, sorted by name (a fixed order, so the
model's prompt cache keeps working): a list of (name doc (param ...))."
  (map (lambda (c) (list (symbol->string (command-name c)) (command-doc c)
                         (map symbol->string (command-params c))))
       (filter (lambda (c) (memq (command-ai c) '(free ask))) (all-commands))))

(define (visible-text s)
  ;; S with every character you would not see, or that changes the order
  ;; of others, as an escape. Newlines stay.
  (string-concatenate
   (map (lambda (c)
          (if (and (not (char=? c #\newline))
                   (memq (char-general-category c) '(Cc Cf Cn Co Cs Zl Zp)))
              (format "\\x~a;" (number->string (char->integer c) 16))
              (string c)))
        (string->list s))))

(define (ai-describe-call name args)
  ;; The real call, for the confirmation: every argument in full, one of
  ;; several lines (a program) as lines of its own, set in.
  (string-append
   (format "~a" name)
   (string-concatenate
    (map (lambda (a)
           (let ((v (cdr a)))
             (if (and (string? v) (string-index v #\newline))
                 (format "~%  ~a =~{~%      ~a~}" (car a) (string-split (visible-text v) #\newline))
                 (format "~%  ~a = ~a" (car a) (visible-text (format "~s" v))))))
         args))))

(define (result->text v)
  (cond ((string? v) v)
        ((unspecified? v) "done")
        (else (call-with-output-string (lambda (p) (write v p))))))

(define ai-confirm-limit 3000)          ; characters you can still judge

(define (ai-call name args)
  "Run command NAME (a string) for the agent with ARGS, an alist of
(param . string). Returns (ok . text) or (error . text). May wait for your
answer when the command is 'ask."
  (let* ((c (find-command (string->symbol name)))
         (ai (and c (command-ai c)))
         (description
          (lambda ()
            (ai-describe-call name (map (lambda (p) (cons p (cdr (assoc (symbol->string p) args))))
                                        (command-params c))))))
    (if (not (memq ai '(free ask)))
        (cons 'error (format "There is no tool named ~a." name))
        (let ((missing (filter (lambda (p) (not (assoc (symbol->string p) args))) (command-params c))))
          (cond
           ((pair? missing)
            (cons 'error (format "~a needs ~{~a~^, ~}." name missing)))
           ((and (eq? ai 'ask) (> (string-length (description)) ai-confirm-limit))
            (cons 'error "Too long for the user to check. Make it shorter, or split it up."))
           ((and (eq? ai 'ask)
                 ;; Cancel is preselected: the dialog may come while you type.
                 (not (eqv? 0 (ask "The agent wants to run a command"
                                   (description)
                                   '("Run" "Cancel")
                                   #t))))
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

(define (agent-path who path)
  ;; PATH made absolute; ~/pass and guarded paths are not there for the
  ;; agent.
  (let* ((p (expand-home path))
         (p (if (and (> (string-length p) 0) (char=? (string-ref p 0) #\/))
                p
                (string-append (current-directory*) "/" p))))
    (when (agent-blocked-path? p)
      (error who "not available" path))
    p))

;; The frontend may request a bounded buffer slice and handle disk I/O
;; in its own process. The path guard and command policy always run first.
(define agent-page-reader (make-parameter #f))

(define-command (read-file path)
  "Read the text file PATH (absolute, or relative to the current folder; ~ for home). An open buffer is read with your unsaved changes."
  #:ai 'free
  (let ((p (agent-path 'read-file path)))
    (set-agent-cursor! p)
    (if (agent-page-reader)
        ((agent-page-reader) p)
        (or (buffer-text p)
            (if (file-exists? p)
                (call-with-input-file p get-string-all*)
                (error 'read-file "no such file" path))))))

;;; ----- proposals ----------------------------------------------------------

;; A change to a file of Scheme can give the agent more commands (#:ai). It
;; is easy to miss in a long edit, so it is asked for on its own.

(define ai-mark-rx
  ;; A command's head, a #:ai with its level, a register-command! with its line.
  (make-regexp "\\(define-command[ \t\r\n]+\\(([^][ \t\r\n()]+)|#:ai[ \t\r\n]+([^ \t\r\n()]+)|(\\(register-command![^\n]*)"))

(define (ai-grants text)
  "What the Scheme code TEXT lets the agent do: a list of lines, such as
\"archive-mail: #:ai 'ask\"."
  (let loop ((at 0) (name "a command") (out '()))
    (let ((m (regexp-exec ai-mark-rx text at)))
      (cond ((not m) (reverse out))
            ((match:substring m 1) => (lambda (n) (loop (match:end m) n out)))
            ((match:substring m 2)
             => (lambda (level)
                  (loop (match:end m) name
                        (if (string=? level "'never") out (cons (format "~a: #:ai ~a" name level) out)))))
            (else (loop (match:end m) name (cons (match:substring m 3) out)))))))

(define (new-ai-grants path old new)
  ;; Those replacing OLD with NEW in PATH would add. The whole file counts,
  ;; not only NEW: an edit may change only the level after a #:ai.
  (if (exists (lambda (end) (string-suffix? end path)) '(".md" ".markdown" ".org" ".txt"))
      '()                               ; prose about it
      (let* ((before (or (buffer-text path)
                         (and (file-exists? path) (call-with-input-file path get-string-all*))
                         ""))
             (at (and (not (string=? old "")) (string-contains before old)))
             (after (if at
                        (string-append (substring before 0 at) new
                                       (substring before (+ at (string-length old)) (string-length before)))
                        (string-append before new)))
             (had (ai-grants before)))
        (filter (lambda (g) (not (member g had))) (ai-grants after)))))

(define (propose-for-agent path old new)
  "Like propose, for an edit the agent made. One that lets the agent do
more than now is asked for first, with Cancel preselected; the proposal
then waits for you as any other."
  (let ((grants (new-ai-grants path old new)))
    (if (or (null? grants)
            (eqv? 0 (ask "The agent wants to change what it may do itself"
                         (visible-text
                          (format "In ~a:~%~{  ~a~%~}'free runs at once, 'ask asks you each time. If you go on, the change is proposed in the buffer; accept it there."
                                  (abbreviate path) grants))
                         '("Show the change" "Cancel")
                         #t)))
        (propose path old new)
        "the user declined: it changes what the agent may do (#:ai)")))

(define-command (propose-edit path old new)
  "Propose replacing OLD with NEW in the text file PATH. OLD must occur exactly once (copy it from read-file, with enough lines around it); for a new or empty file OLD is empty. The change shows in the user's buffer and they accept or reject it, maybe after changing it; you are told with their next message. Make one proposal per place."
  #:ai 'free
  (let* ((p (agent-path 'propose-edit path))
         (r (propose-for-agent p old new)))
    (if (string? r)
        (error 'propose-edit r)
        (format "Proposed (number ~a) in ~a. The user answers it in the buffer." r (abbreviate p)))))

(define (proposal-note answer)
  ;; What the agent is told about an answer.
  (let ((path (abbreviate (list-ref answer 0)))
        (proposed (list-ref answer 2))
        (now (list-ref answer 3))
        (accepted? (list-ref answer 4)))
    (cond ((not accepted?) (format "The user rejected your edit in ~a." path))
          ((string=? now proposed) (format "The user accepted your edit in ~a." path))
          (else (format "The user changed your edit in ~a, then accepted it. You proposed:~%~a~%It now reads:~%~a"
                        path proposed now)))))

(define (answer-proposal-command accept?)
  (let ((r (answer-proposal accept?)))
    (if r
        (begin (run-hook 'proposal-answered (proposal-note r))
               (message (if accept? "Accepted" "Rejected")))
        (message "No proposal here"))))

(define-command (accept-proposal)
  "Accept the proposal at or after the cursor: the change stays, one undo takes it back."
  (answer-proposal-command #t))

(define-command (reject-proposal)
  "Reject the proposal at or after the cursor: the old text comes back."
  (answer-proposal-command #f))

(define (proposal-chat! name)
  "Register this window's existing output page NAME as the chat. From it,
next-proposal shows the document in another window. #f clears it."
  (%request (list 'proposal-chat name)))

(define-command (next-proposal)
  "Go to the next proposal. From chat, open or focus its document window."
  (%request '(next-proposal)))
