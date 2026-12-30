;;; environment.scm: a project's own tools. The nearest folder upwards with
;;; a manifest.scm, guix.scm or flake.nix says which programs a project
;;; needs; Hubert loads them once (guix shell, nix develop), in the
;;; background, and keeps the variables that differ from its own. Language
;;; servers, compile and the shell page run with them.
;;;
;;;   (with-environment PATH PROC)   PROC gets the variables, once known
;;;   (environment-command VARS ARGV)  ARGV run with them
;;;
;;; These files are programs that come with the project, so nothing of one
;;; runs before you said yes to this version of it. The answers are in
;;; ~/.local/state/hubert/environments.scm. No command here is one the
;;; agent may run.

(define-option project-environments
  '(("manifest.scm" "guix" "shell" "-m" "manifest.scm" "--")
    ("guix.scm" "guix" "shell" "-D" "-f" "guix.scm" "--")
    ("flake.nix" "nix" "develop" "--no-write-lock-file" "." "-c"))
  "The files that describe a project's tools: a file's name, then the
command that runs another command (put after it) with these tools, in the
file's folder. In a folder the first one counts whose program is on PATH.
'() turns project environments off.")

;; STATE: new, asking, loading, ready, failed, declined, or shown (declined
;; until you come back from reading the file). STAMP: the file's times when
;; it got there. WAITING: ((window path proc) ...).
(define-record-type environment
  (fields file argv (mutable state) (mutable stamp) (mutable vars)
          (mutable waiting) (mutable window) (mutable output) (mutable reading)))

(define *environments* (make-hash-table)) ; file -> environment
(define *environment-of-process* (make-eqv-hashtable))
(define next-environment-process 900000)
(define environment-buffer "*environment*")

(define (on-path? program . path)
  "Whether PROGRAM is in one of the folders of PATH (default: Hubert's own)."
  (if (string-prefix? "/" program)
      (file-exists? program)
      (exists (lambda (dir) (file-exists? (string-append dir "/" program)))
              (parse-path (or (if (pair? path) (car path) (getenv "PATH")) "")))))

;;; ----- which one ----------------------------------------------------------

(define (environment-in dir)
  ;; The entry of project-environments for DIR, #f to look further up, or
  ;; none: a .fhs project needs a container (Schemium's dev), which a set
  ;; of variables cannot be.
  (let ((entry (find (lambda (e)
                       (and (file-exists? (string-append dir "/" (car e))) (on-path? (cadr e))))
                     (option 'project-environments))))
    (if (and entry (string=? (cadr entry) "guix") (file-exists? (string-append dir "/.fhs")))
        'none
        entry)))

(define (environment-for path)
  "The environment of the project PATH (a file or folder) is in, or #f."
  (let loop ((dir (if (file-is-directory*? path) path (path-parent path))))
    (let ((entry (and (not (string=? dir "")) (environment-in dir))))
      (cond ((pair? entry)
             (let ((file (string-append (if (string=? dir "/") "" dir) "/" (car entry))))
               (or (hash-ref *environments* file)
                   (let ((e (make-environment file (cdr entry) 'new #f '() '() #f '() 'before)))
                     (hash-set! *environments* file e)
                     e))))
            ((or (eq? entry 'none) (member dir '("" "/"))) #f)
            (else (loop (path-parent dir)))))))

(define (file-is-directory*? path)
  (false-if-exception (file-is-directory? path)))

(define (environment-name e)
  ;; "manifest.scm of ~/projects/demo"
  (format "~a of ~a" (path-last (environment-file e)) (abbreviate (path-parent (environment-file e)))))

;;; ----- your permission ----------------------------------------------------

(define (environment-files e)
  ;; What the permission is for. A flake's lock file says which versions run.
  (let ((file (environment-file e)))
    (cons file
          (if (string-suffix? "/flake.nix" file)
              (filter file-exists? (list (string-append (path-parent file) "/flake.lock")))
              '()))))

(define (environment-stamp-now e)
  (map (lambda (f)
         (let ((st (false-if-exception (stat f))))
           (and st (list f (stat:mtime st) (stat:mtimensec st) (stat:size st)))))
       (environment-files e)))

(define (environment-hash e)
  ;; Of the files' content, or #f when it cannot be told.
  (let ((sums (map (lambda (f)
                     (let-values (((lines code) (sh-lines "/" (string-append "sha256sum < " (shell-quote f)) #t)))
                       (and (eqv? code 0) (pair? lines) (car (string-tokenize (car lines))))))
                   (environment-files e))))
    (and (for-all values sums) (string-join sums " "))))

(define (environment-answers-file)
  (string-append (or (getenv "XDG_STATE_HOME") (string-append (home-directory) "/.local/state"))
                 "/hubert/environments.scm"))

(define (environment-answers)
  ;; ((file hash yes|never) ...)
  (let ((v (false-if-exception (call-with-input-file (environment-answers-file) read))))
    (if (list? v) v '())))

(define (environment-answer! e hash answer)
  (let* ((file (environment-answers-file))
         (new (string-append file ".new"))
         (answers (remp (lambda (a) (equal? (car a) (environment-file e))) (environment-answers))))
    (let mkdirs ((d (path-parent file)))
      (unless (file-exists? d) (mkdirs (path-parent d)) (mkdir d)))
    (call-with-output-file new
      (lambda (p)
        (display ";; Which project environments Hubert may load (environment.scm).\n(" p)
        (for-each (lambda (a) (write a p) (display "\n" p)) (cons (list (environment-file e) hash answer) answers))
        (display ")\n" p)))
    (rename-file new file)))

(define (environment-verdict e)
  ;; yes, never, changed (you allowed another version) or #f.
  (let ((a (assoc (environment-file e) (environment-answers))))
    (cond ((not a) #f)
          ((eq? (caddr a) 'never) 'never)
          ((equal? (cadr a) (environment-hash e)) 'yes)
          (else 'changed))))

(define (environment-ask! e)
  ;; Ask in a new event, so nothing that is going on waits for the answer.
  (environment-state-set! e 'asking)
  (environment-window-set! e (window-id))
  (later (window-id)
    (lambda ()
      (let* ((stamp (environment-stamp-now e))
             (hash (environment-hash e))
             (file (path-last (environment-file e)))
             (answer (ask (format "Use the tools of ~a?" (abbreviate (path-parent (environment-file e))))
                          (format "~a Loading them runs ~a, a program that comes with the project."
                                  (if (eq? (environment-verdict e) 'changed)
                                      (format "~a has changed since you allowed it." file)
                                      (format "The project says in ~a which it needs." file))
                                  file)
                          ;; Enter, also one meant for the text, is harmless.
                          (list (string-append "Show " file) "Use them" "Never here" "Not now"))))
        (cond ((not (eq? (environment-state e) 'asking))) ; answered in another window
              ((not (equal? stamp (environment-stamp-now e))) (environment-ask! e))
              (else
               (environment-stamp-set! e stamp)
               (case answer
                 ((0) (environment-settle! e 'shown)
                      (open-file (environment-file e)))
                 ((1) (if hash
                          (begin (environment-answer! e hash 'yes) (environment-load! e))
                          (begin (message "Cannot read ~a" (environment-name e))
                                 (environment-settle! e 'declined))))
                 ((2) (environment-answer! e "" 'never)
                      (environment-settle! e 'declined))
                 (else (environment-settle! e 'declined)))))))))

;;; ----- loading ------------------------------------------------------------

(define environment-mark "--- hubert: the environment ---")

;; Its own of these a process keeps: nix develop, for one, sets a TMPDIR
;; it deletes when it ends.
(define environment-ignored
  '("PWD" "OLDPWD" "SHLVL" "_" "SHELL" "HOME" "USER" "LOGNAME" "TERM"
    "TMPDIR" "TEMPDIR" "TMP" "TEMP" "NIX_BUILD_TOP"))

(define (environment-load! e)
  (let ((id next-environment-process))
    (set! next-environment-process (+ id 1))
    (hashtable-set! *environment-of-process* id e)
    (environment-state-set! e 'loading)
    (environment-stamp-set! e (environment-stamp-now e))
    (environment-output-set! e '())
    (environment-reading-set! e 'before)
    (message "Loading ~a …" (environment-name e))
    (output-append environment-buffer (format "~a: ~a\n" (environment-name e)
                                              (string-join (environment-argv e) " ")))
    ;; env -0 with newlines and NULs swapped (\1 for a newline), so a line
    ;; is a variable.
    (process-start id "sh" "-c"
                   (string-append "cd " (shell-quote (path-parent (environment-file e)))
                                  " && exec 2>&1 </dev/null && "
                                  (string-join (map shell-quote (environment-argv e)) " ")
                                  " sh -c "
                                  (shell-quote (format "echo '~a'; env -0 | tr '\\n\\0' '\\1\\n'; echo '~a'"
                                                       environment-mark environment-mark))))))

(define (environment-differences lines)
  ;; The variables in LINES that Hubert does not have like that.
  (let ((own (environ)))
    (filter-map (lambda (l)
                  (let* ((v (string-map (lambda (c) (if (char=? c #\x1) #\newline c)) l))
                         (end (string-index v #\=)))
                    (and end (not (member v own)) (not (member (substring v 0 end) environment-ignored)) v)))
                lines)))

(add-hook! 'process-output
  (lambda (id line)
    (let ((e (hashtable-ref *environment-of-process* id #f)))
      (when e
        (case (environment-reading e)
          ((before)
           (if (string=? line environment-mark)
               (begin (environment-reading-set! e 'variables) (environment-output-set! e '()))
               (begin (environment-output-set! e (cons line (environment-output e)))
                      (output-append environment-buffer (string-append line "\n")))))
          ((variables)
           (if (string=? line environment-mark)
               (environment-reading-set! e 'after)
               (environment-output-set! e (cons line (environment-output e))))))))))

(add-hook! 'process-exit
  (lambda (id code)
    (let ((e (hashtable-ref *environment-of-process* id #f)))
      (when e
        (hashtable-delete! *environment-of-process* id)
        (let ((output (environment-output e)))
          (environment-output-set! e '())
          (cond
           ;; Killed with the window it was started from: whoever waits in
           ;; another one starts it again.
           ((not code) (environment-settle! e 'new))
           ((and (zero? code) (eq? (environment-reading e) 'after))
            (let ((vars (environment-differences output))
                  (old (environment-vars e)))
              (environment-vars-set! e vars)
              (environment-settle! e 'ready)
              (output-append environment-buffer "[ready]\n")
              (message "Using ~a" (environment-name e))
              (unless (equal? vars old) (run-hook 'environment-changed (environment-file e)))))
           (else
            (environment-vars-set! e '())
            (environment-settle! e 'failed)
            (output-append environment-buffer (format "[exit ~a]\n" code))
            (message "~a does not load, going on without it: ~a (more in ~a)"
                     (environment-name e)
                     (environment-reason output)
                     environment-buffer))))))))

(define (environment-reason output)
  ;; The line of OUTPUT (newest first) that says best what went wrong.
  (let ((lines (filter (lambda (l) (not (string-null? l))) (map string-trim-both output))))
    (cond ((find (lambda (l) (string-contains-ci l "error")) (reverse lines)) => values)
          ((pair? lines) (car lines))
          (else "no reason given"))))

(define (environment-settle! e state)
  ;; E is in STATE now: those who wait look again, each in its window.
  (environment-state-set! e state)
  (let ((waiting (reverse (environment-waiting e))))
    (environment-waiting-set! e '())
    (for-each (lambda (w) (later (car w) (lambda () (with-environment (cadr w) (caddr w)))))
              waiting)))

;;; ----- using one ----------------------------------------------------------

(define (environment-check! e)
  ;; Notice a changed file, and what you answered before.
  (unless (or (memq (environment-state e) '(new asking loading))
              (equal? (environment-stamp e) (environment-stamp-now e)))
    (environment-state-set! e 'new))
  (when (eq? (environment-state e) 'new)
    (case (environment-verdict e)
      ((yes) (environment-load! e))
      ((never) (environment-stamp-set! e (environment-stamp-now e))
               (environment-state-set! e 'declined)))))

(define (with-environment path proc)
  "Call PROC with the variables (\"NAME=VALUE\" ...) of the project PATH is
in: at once if they are known or there are none ('()), else later, after
asking you and loading them. PROC runs in this window."
  (let ((e (environment-for path)))
    (when e (environment-check! e))
    (case (if e (environment-state e) 'none)
      ((ready) (proc (environment-vars e)))
      ((new asking loading)
       (environment-waiting-set! e (cons (list (window-id) path proc) (environment-waiting e)))
       ;; Asked in another window, which may be gone: ask here too.
       (when (or (eq? (environment-state e) 'new)
                 (and (eq? (environment-state e) 'asking)
                      (not (eqv? (environment-window e) (window-id)))))
         (environment-ask! e)))
      (else (proc '())))))

(define (known-environment path)
  "The variables of the project PATH is in, or #f while they are not known.
Starts and asks nothing."
  (let ((e (environment-for path)))
    (case (if e (environment-state e) 'none)
      ((ready) (environment-vars e))
      ((new asking loading) #f)
      (else '()))))

(define (environment-command vars argv)
  "The command ARGV (a list) with the variables VARS set."
  (if (null? vars) argv (cons "env" (append vars argv))))

(define (environment-path vars)
  "The PATH in VARS, else Hubert's own."
  (let ((p (find (lambda (v) (string-prefix? "PATH=" v)) vars)))
    (if p (substring p 5) (or (getenv "PATH") ""))))

(define *shown-environment* #f)         ; of the file you look at

(add-hook! 'current-changed
  ;; One you allowed loads when you open a file of its project; the
  ;; question comes with the first thing that needs an answer.
  (lambda (path)
    (let ((e (and (string-prefix? "/" path) (environment-for path))))
      (set! *shown-environment* e)
      (when (and e (not (file-is-directory*? path)))
        (when (and (eq? (environment-state e) 'shown) (not (string=? path (environment-file e))))
          (environment-state-set! e 'new))
        (unless (eq? (environment-state e) 'shown)
          (environment-check! e))))))

(add-hook! 'tick
  ;; The file you look at belongs to a project whose environment you use,
  ;; and that has changed: load it again (or ask).
  (lambda ()
    (let ((e *shown-environment*))
      (when (and e (memq (environment-state e) '(ready failed)))
        (with-environment (environment-file e) (lambda (vars) #t))))))

(define-command (project-environment)
  "Load the tools of this project (its manifest.scm, guix.scm or
flake.nix) again, asking first if you have not allowed it."
  (let ((e (environment-for (or (current-file) (current-directory*)))))
    (cond ((not e)
           (message "No ~a here whose program is on PATH"
                    (string-join (map car (option 'project-environments)) ", ")))
          ((eq? (environment-state e) 'loading) (message "Still loading ~a" (environment-name e)))
          (else
           (if (eq? (environment-verdict e) 'yes)
               (environment-load! e)
               (environment-ask! e))))))

(define-status-segment (environment)
  (let ((e *shown-environment*))
    (if e
        (let ((name (path-last (environment-file e))))
          (case (environment-state e)
            ((ready) name)
            ((loading) (string-append "loading " name))
            ((failed) (string-append name " failed"))
            (else "")))
        "")))
