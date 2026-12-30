;;; Tests for the built-in Scheme that runs without the editor: kinds and
;;; q, and what the agent may do (ai.scm). The boundary to Rust is played
;;; by stubs. Run: guile --no-auto-compile -s scheme/tests/run.scm
;;; (cargo test runs it too, app/tests/scheme.rs).

(use-modules (srfi srfi-64))

(define here (dirname (current-filename)))
(define tmp (string-append (or (getenv "TMPDIR") "/tmp") "/hubert-scheme-test-" (number->string (getpid))))
(define home (string-append tmp "/home"))
(define project (string-append home "/projects/demo"))

(define (mkdir-p d) (unless (file-exists? d) (mkdir-p (dirname d)) (mkdir d)))
(define (write-file path text)
  (mkdir-p (dirname path))
  (call-with-output-file path (lambda (p) (display text p))))

(write-file (string-append home "/notes/picker.md")
            "# Moving the picker to Guile\ntags: guix, hubert\n\nThe preview does not work yet.\n")
(write-file (string-append home "/notes/old.org")
            "#+title: An old note\n#+filetags: :archive:\nNothing here.\n")
(utime (string-append home "/notes/old.org") 1000000000 1000000000)
(write-file (string-append home "/pass/bank.age") "encrypted")
(write-file (string-append home "/pass/bank.scm") "((host . \"bank.example\") (user . \"me\") (tags . (money)))")
(write-file (string-append project "/.git/HEAD") "ref: refs/heads/main\n")
(write-file (string-append project "/main.scm") "(display \"hello\")\n")
(symlink (string-append home "/pass/bank.scm") (string-append project "/link.scm"))

;; The editor, played by stubs.
(define requests '())
(define open-buffers (list (cons (string-append project "/main.scm") "(display \"unsaved\")\n")))
(define root project)
(define window 1)
(define looking-at #f)
(define (%request d) (set! requests (cons d requests)))
(define (%query q)
  (case (car q)
    ((home) home)
    ((current-directory) project)
    ((project-root) root)
    ((window-id) window)
    ((current-file) looking-at)
    ((editor-context) '())
    ((buffer-text) (let ((b (assoc (cadr q) open-buffers))) (if b (cdr b) #f)))
    (else #f)))
(define (%log s) #t)
(define (%set-keymaps d) #t)
(define (hubert-condition->string c)     ; as in guile/src/lib.rs
  (string-trim-right
   (call-with-output-string
     (lambda (p)
       (if (exception? c)
           (print-exception p #f (exception-kind c) (exception-args c))
           (write c p))))))

(for-each (lambda (f) (load (string-append here "/../hubert/" f)))
          '("core.scm" "kinds.scm" "ai.scm" "keys.scm" "environment.scm" "shell.scm" "repl.scm"
            "changes.scm" "compile.scm" "lsp.scm"))

(define (ok? r) (eq? (car r) 'ok))
(define (text r) (cdr r))

(test-begin "hubert-scheme")

(test-group "q"
  (test-equal "a word finds a note by its text" '("Moving the picker to Guile")
    (map title (q 'note "preview")))
  (test-equal "fields and ages" '("Moving the picker to Guile")
    (map title (q 'note (field 'tags "guix") (since "30d"))))
  (test-equal "before" '("An old note") (map title (q 'note (before "2020-01-01"))))
  (test-equal "org titles and tags" '("archive") (tags (car (q 'note "old"))))
  (test-equal "sort and limit" 1 (length (q 'note (sort-by 'changed >) (limit 1))))
  (test-equal "you see the pass kind" '("bank.example") (map (lambda (r) (record-ref r 'host)) (q 'pass)))
  (test-assert "files of the project" (pair? (q 'file "main"))))

(test-group "tools"
  (let ((names (map car (ai-tools))))
    (test-assert "eval-scheme is a tool" (member "eval-scheme" names))
    (test-assert "read-file is a tool" (member "read-file" names))
    (test-assert "a command without #:ai is not" (not (member "save" names))))
  (define-command (archive-mail query) "Archive all mail matching QUERY." #:ai 'ask query)
  (test-equal "a command's arguments go with it" '("archive-mail" "Archive all mail matching QUERY." ("query"))
    (assoc "archive-mail" (ai-tools)))
  (define-command (wipe-disk) "Erase everything." 'wiped)
  (test-assert "a command without #:ai is not offered" (not (assoc "wipe-disk" (ai-tools))))
  (test-equal "and does not exist for the agent"
    '(error . "There is no tool named wipe-disk.") (ai-call "wipe-disk" '()))
  (test-equal "missing arguments are an error" 'error (car (ai-call "read-file" '()))))

(test-group "ask"
  (let* ((answer #f) (shown #f) (resume #f))
    (call-with-prompt *event-prompt*
      (lambda () (set! answer (ai-call "archive-mail" '(("query" . "from:anna")))))
      (lambda (k id request) (set! resume k) (set! shown request)))
    (test-equal "'ask waits for a confirmation" 'confirm (car shown))
    (test-assert "which shows the real call" (string-contains (cadddr shown) "query = \"from:anna\""))
    (resume 0)
    (test-equal "and runs it after yes" '(ok . "from:anna") answer)))

(define (ev code) (ai-call "eval-scheme" (list (cons "code" code))))
(define (rd path) (ai-call "read-file" (list (cons "path" path))))

(test-group "eval-scheme"
  (let ((r (ev "(map title (q 'note \"picker\"))")))
    (test-assert "it finds a note" (and (ok? r) (string-contains (text r) "Moving the picker to Guile"))))
  (let ((r (ev "(q 'pass)")))
    (test-equal "it cannot find a password" 'error (car r))
    (test-assert "the pass kind does not exist" (string-contains (text r) "no kind pass"))
    (test-assert "nothing about the bank" (not (string-contains (text r) "bank"))))
  (test-assert "kinds leave out pass" (not (string-contains (text (ev "(kinds)")) "pass")))
  (test-equal "no files" 'error (car (ev "(open-input-file \"/etc/passwd\")")))
  (test-equal "no editor" 'error (car (ev "(%request '(message \"hi\"))")))
  (set! eval-time-limit 0.5)
  (test-equal "endless loops end" 'error (car (ev "(let loop () (loop))")))
  (test-equal "bad code is an error" 'error (car (ev "(+ 1")))
  (set! root home)
  (test-assert "the file kind hides ~/pass from the agent"
    (not (string-contains (text (ev "(map record-path (q 'file \"bank\"))")) "/pass/")))
  (set! root project))

(test-group "read-file"
  (test-equal "an open buffer with unsaved text" '(ok . "(display \"unsaved\")\n") (rd "main.scm"))
  (test-equal "~/pass is not available" 'error (car (rd "~/pass/bank.scm")))
  (test-equal "nor through a symlink" 'error (car (rd "link.scm")))
  (test-equal "a missing file" 'error (car (rd "nope.txt"))))

(test-group "proposals"
  (define (pe path old new)
    (ai-call "propose-edit" (list (cons "path" path) (cons "old" old) (cons "new" new))))
  (define (answered thunk reply)
    ;; Runs THUNK until it waits for the editor, answers REPLY; returns
    ;; (request . value).
    (let ((req #f) (v #f))
      (call-with-prompt *event-prompt*
        (lambda () (set! v (thunk)))
        (lambda (k id request) (set! req request) (k reply)))
      (cons req v)))
  (let ((r (answered (lambda () (pe "main.scm" "unsaved" "saved")) 1)))
    (test-equal "propose-edit asks the editor for a proposal"
      (list 'propose (string-append project "/main.scm") "unsaved" "saved")
      (list (car (car r)) (caddr (car r)) (cadddr (car r)) (car (cddddr (car r)))))
    (test-assert "and says it is proposed" (and (ok? (cdr r)) (string-contains (text (cdr r)) "Proposed"))))
  (let ((r (answered (lambda () (pe "main.scm" "nothing" "x")) "old does not occur in the file")))
    (test-assert "the editor's refusal is an error"
      (and (eq? 'error (cadr r)) (string-contains (cddr r) "old does not occur in the file"))))
  (test-equal "not in ~/pass" 'error (car (pe "~/pass/bank.scm" "me" "you")))
  (let* ((notes '())
         (hook (lambda (n) (set! notes (cons n notes)))))
    (add-hook! 'proposal-answered hook)
    (answered accept-proposal (list "/p/a.txt" "old" "new" "new" #t))
    (answered accept-proposal (list "/p/a.txt" "old" "new" "newer" #t))
    (answered reject-proposal (list "/p/a.txt" "old" "new" "new" #f))
    (remove-hook! 'proposal-answered hook)
    (test-equal "the agent is told the answers"
      '("The user rejected your edit in /p/a.txt."
        "The user changed your edit in /p/a.txt, then accepted it. You proposed:\nnew\nIt now reads:\nnewer"
        "The user accepted your edit in /p/a.txt.")
      notes))
  (test-assert "reading shows the agent's cursor"
    (begin (rd "main.scm") (equal? (car requests) (list 'agent-cursor (string-append project "/main.scm") 0)))))

(test-group "repl"
  (define said "")
  (define closed? #f)
  (define s (new-repl-session (lambda (t) (set! said (string-append said t)))
                              (lambda () (set! closed? #t)) "> "))
  (define (feed text) (set! said "") (repl-feed! s text) said)
  (test-equal "a value, then the prompt" "3\n> " (feed "(+ 1 2)\n"))
  (test-equal "several on a line, a comment, two values" "1\n2\n3\n> " (feed "1 (values 2 3) ; done\n"))
  (test-equal "an unfinished expression waits" "" (feed "(string-append \"a\"\n"))
  (test-equal "and goes on" "\"ab\"\n> " (feed "\"b\")\n"))
  (test-equal "an open string too" "" (feed "\"x\n"))
  (test-equal "and ends" "\"x\\ny\"\n> " (feed "y\"\n"))
  (test-equal "what it prints" "hi\n> " (feed "(display \"hi\")\n"))
  (test-assert "an error is text, and it goes on"
    (let ((r (feed "(car '())\n")))
      (and (string-contains r "car") (string-suffix? "> " r) (equal? "1\n> " (feed "1\n")))))
  (test-assert "a stray parenthesis" (string-suffix? "> " (feed ")\n")))
  (test-equal "an empty line" "> " (feed "\n"))
  (test-assert ",doc" (string-contains (feed ",doc save\n") "Save the current file"))
  (test-assert ",doc of a procedure" (string-contains (feed ",doc abbreviate\n") "home folder"))
  (test-assert ",apropos" (string-contains (feed ",apropos define-kind\n") "define-kind"))
  (let ((resume #f))
    (set! said "")
    (call-with-prompt *event-prompt*
      (lambda () (repl-feed! s "(confirm \"Sure?\") 7\n"))
      (lambda (k id request) (set! resume k)))
    (test-equal "an expression may wait for you" "" said)
    (repl-feed! s "8\n")
    (test-equal "later ones wait behind it" "" said)
    (resume 0)
    (test-equal "then all of them go on" "#t\n7\n8\n> " said))
  (let ((resume #f))
    (call-with-prompt *event-prompt*
      (lambda () (repl-feed! s "(confirm \"Sure?\")\n"))
      (lambda (k id request) (set! resume k)))
    (repl-drop! s)
    (set! said "")
    (resume 0)
    (test-equal "an answer after you gave up is dropped" "" said)
    (test-equal "and it goes on" "1\n> " (feed "1\n")))
  (feed ",q\n")
  (test-assert ",q closes" closed?))

(test-group "environments"
  ;; A guix that says when it runs, and gives what is in tools/.
  (define log (string-append tmp "/guix.log"))
  (define demo (string-append home "/projects/env"))
  (define manifest (string-append demo "/manifest.scm"))
  (define source (string-append demo "/src/main.py"))
  (define own-path (getenv "PATH"))
  (define (program path text) (write-file path (string-append "#!/bin/sh\n" text)) (chmod path #o755))
  (define (runs) (if (file-exists? log) (length (string-split (string-trim-both (file-text log)) #\newline)) 0))
  ;; The editor: what Scheme asked for since the last pump, in order;
  ;; processes run to their end.
  (define answers '())                  ; for dialogs, in order
  (define asked '())                    ; what dialogs said, newest first
  (define started '())                  ; servers and compile, newest first
  (define stopped '())
  (define said '())
  (define (event thunk)
    (call-with-prompt *event-prompt* thunk
      (lambda (k id request)
        (when request
          (set! asked (cons request asked))
          (let ((a (if (pair? answers) (car answers) 3)))
            (set! answers (if (pair? answers) (cdr answers) '()))
            (event (lambda () (k a))))))))
  (define (pump!)
    (let ((now (reverse requests)))
      (set! requests '())
      (unless (null? now)
        (for-each
         (lambda (r)
           (case (car r)
             ((run-hook) (let ((w window))
                           (set! window (cadr r))
                           (event (lambda () (apply run-hook (cddr r))))
                           (set! window w)))
             ((message) (set! said (cons (cadr r) said)))
             ((process-stop) (set! stopped (cons (cadr r) stopped)))
             ((process-start-json) (set! started (cons (cddr r) started)))
             ((process-start)
              (if (>= (cadr r) 900000)
                  (let* ((port (apply open-pipe* OPEN_READ (cddr r)))
                         (lines (let loop ((acc '()))
                                  (let ((l (read-line port)))
                                    (if (eof-object? l) (reverse acc) (loop (cons l acc))))))
                         (code (status:exit-val (close-pipe port))))
                    (for-each (lambda (l) (event (lambda () (run-hook 'process-output (cadr r) l)))) lines)
                    (event (lambda () (run-hook 'process-exit (cadr r) code))))
                  (set! started (cons (cddr r) started))))))
         now)
        (pump!))))
  (define (look path)
    (set! looking-at path)
    (event (lambda () (run-hook 'current-changed path)))
    (pump!))
  (define (reset!) (set! asked '()) (set! started '()) (set! stopped '()) (set! said '()))
  (define (forget!) (hash-clear! *environments*) (hash-clear! *servers*) (reset!))
  (define (started? program) (any (lambda (argv) (member program argv)) started))
  (define (variable name)
    (let ((v (find (lambda (v) (string-prefix? (string-append name "=") v)) (or (known-environment source) '()))))
      (and v (substring v (+ 1 (string-length name))))))
  (setenv "XDG_STATE_HOME" (string-append tmp "/state"))
  (write-file (string-append demo "/.git/HEAD") "")
  (write-file source "print(1)\n")
  (write-file (string-append demo "/README") "hello\n")
  (write-file manifest "(first version)\n")
  (program (string-append demo "/tools/pyright-langserver") "")
  (set! requests '())

  ;; Without guix there are no environments.
  (look source)
  (test-equal "no guix: no question" '() asked)
  (test-equal "and no server" '() started)
  (test-equal "and nothing is unknown" '() (known-environment source))

  (program (string-append tmp "/bin/guix")
           (string-append "echo \"$*\" >> " log "
echo building >&2
grep -q broken manifest.scm && { echo 'error: this manifest is broken' >&2; echo '  at line 1' >&2; exit 1; }
while [ \"$1\" != -- ]; do shift; done; shift
export PATH=\"$PWD/tools:$PATH\" LINES='one
two' TMPDIR=/gone MANIFEST=\"$(cat manifest.scm)\"
exec \"$@\"\n"))
  (setenv "PATH" (string-append tmp "/bin:" own-path))
  (forget!)

  (look (string-append demo "/README"))
  (test-equal "a file that needs no tools asks nothing" '() asked)
  (look source)
  (test-equal "a source file asks once" 1 (length asked))
  (test-assert "naming the file" (string-contains (cadddr (car asked)) "manifest.scm"))
  (test-equal "and without a yes the project runs nothing" 0 (runs))
  (test-equal "no server either" '() started)
  (look (string-append demo "/README"))
  (look source)
  (test-equal "Not now holds until Hubert ends" 1 (length asked))

  (forget!)
  (set! answers '(0))
  (look source)
  (test-assert "Enter only shows the file" (and (= 0 (runs)) (= 1 (length asked))))
  (look manifest)
  (test-equal "looking at it asks nothing" 1 (length asked))
  (set! answers '(1))
  (look source)
  (test-equal "coming back asks again" 2 (length asked))
  (test-equal "yes runs guix once" 1 (runs))
  (test-assert "and starts the project's server" (started? "pyright-langserver"))
  (test-equal "with a value of two lines" "one\ntwo" (variable "LINES"))
  (test-assert "but not guix's TMPDIR" (not (variable "TMPDIR")))

  (forget!)
  (look source)
  (test-assert "the answer is remembered" (and (null? asked) (= 2 (runs)) (started? "pyright-langserver")))
  (reset!)
  (look (string-append demo "/README"))
  (look source)
  (test-assert "it is loaded once" (and (= 2 (runs)) (null? started)))

  (event (lambda () (compile-run! demo "make")))
  (pump!)
  (test-assert "compile has the project's tools"
    (and (equal? "env" (caar started)) (any (lambda (a) (string-contains a "/tools:")) (car started))))
  (set! shell-folder (string-append demo "/src"))
  (event (lambda () (shell-run! "ls")))
  (pump!)
  (test-assert "the shell page too" (any (lambda (a) (string-contains a "/tools:")) (car started)))

  (reset!)
  (program (string-append demo "/tools/other") "")
  (write-file manifest "(second version)\n")
  (event (lambda () (run-hook 'tick)))
  (pump!)
  (test-assert "a changed file asks again"
    (and (= 1 (length asked)) (string-contains (cadddr (car asked)) "has changed")))
  (test-equal "and is not run before that" 2 (runs))
  (test-assert "servers that run stay" (null? stopped))
  (set! answers '(1))
  (event (lambda () (project-environment)))
  (pump!)
  (test-equal "the command asks too" 2 (length asked))
  (test-equal "and yes loads the new version" 3 (runs))
  (test-assert "which restarts the servers" (and (pair? stopped) (started? "pyright-langserver")))

  (reset!)
  (set! answers '(1))
  (write-file manifest "(broken version)\n")
  (event (lambda () (compile-run! demo "make")))
  (test-assert "compile waits for the answer" (not (started? "sh")))
  (pump!)
  (test-assert "a broken file shows guix's error"
    (any (lambda (m) (string-contains m "this manifest is broken")) said))
  (test-equal "and compile runs with Hubert's own tools" "sh" (caar started))
  (test-assert "the server goes on" (null? stopped))

  (forget!)
  (write-file manifest "(third version)\n")
  (set! answers '(2))
  (look source)
  (forget!)
  (write-file manifest "(fourth version)\n")
  (look source)
  (test-assert "Never here is remembered, whatever the file says" (and (null? asked) (= 4 (runs))))

  ;; Two windows wait for the same one.
  (delete-file (environment-answers-file))
  (forget!)
  (let ((got '()))
    (define (wait-in w)
      (set! window w)
      (event (lambda () (with-environment source (lambda (vars) (set! got (cons (list window (pair? vars)) got)))))))
    (set! answers '(1 1))
    (wait-in 1)
    (wait-in 2)
    (set! window 1)
    (pump!)
    (test-equal "each goes on in its own window" '((1 #t) (2 #t)) (sort got (lambda (a b) (< (car a) (car b)))))
    (test-equal "and it is loaded once" 5 (runs)))

  (write-file (string-append demo "/.fhs") "")
  (forget!)
  (look source)
  (test-assert "a .fhs project is left alone" (and (null? asked) (equal? '() (known-environment source))))
  (delete-file (string-append demo "/.fhs"))
  (test-assert "the agent cannot say yes"
    (and (find-command 'project-environment) (not (assoc "project-environment" (ai-tools)))
         (eq? 'error (car (ai-call "project-environment" '())))))
  (setenv "PATH" own-path))

(define failures (test-runner-fail-count (test-runner-current)))
(test-end "hubert-scheme")
(system* "rm" "-rf" tmp)
(exit (zero? failures))
