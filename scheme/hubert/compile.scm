;;; compile.scm: the *compile* page. Run a build or test command in the
;;; project, watch its output, and go to the places it names (file:line or
;;; file:line:col): Enter on a line, or F8 / Shift+F8 from anywhere.
;;; A page like *changes*: an output buffer, a process and a buffer keymap.

(define compile-buffer "*compile*")
(define compile-process 4714)
(define compile-root #f)
(define compile-command #f)
(define compile-started 0)
(define compile-lines '#())             ; the output so far, for F8
(define compile-count 0)
(define compile-at -1)                  ; the line F8 went to last
(define compile-running? #f)
(define compile-waiting #f)             ; a fresh pair until the environment is there
(define compile-history (make-hash-table)) ; root -> commands, newest first

(define (compile-guesses root)
  ;; Commands the files in ROOT suggest.
  (define (has? f) (file-exists? (string-append root "/" f)))
  (append (if (has? "Cargo.toml") '("cargo build" "cargo test" "cargo clippy") '())
          (if (has? "Makefile") '("make" "make test") '())
          (if (has? "package.json") '("npm run build" "npm test") '())
          (if (has? "go.mod") '("go build ./..." "go test ./...") '())
          (if (has? "guix.scm") '("guix build -f guix.scm") '())
          (if (has? "flake.nix") '("nix build") '())))

(define* (compile-location line #:optional (root compile-root))
  ;; (path line col) for the first file:line[:col] in LINE naming a file
  ;; that exists (below ROOT), with line and col 0-based; else #f.
  (let loop ((start 0))
    (let ((m (string-match "([^ \t:()'\"<>]+):([0-9]+)(:([0-9]+))?" line start)))
      (and m
           (let* ((name (match:substring m 1))
                  (path (if (string-prefix? "/" name) name (string-append root "/" name))))
             (if (and (file-exists? path) (not (file-is-directory? path)))
                 (list path
                       (max 0 (- (string->number (match:substring m 2)) 1))
                       (if (match:substring m 4) (max 0 (- (string->number (match:substring m 4)) 1)) 0))
                 (loop (match:end m))))))))

(define (compile-push-line! line)
  (when (= compile-count (vector-length compile-lines))
    (let ((bigger (make-vector (max 64 (* 2 compile-count)) "")))
      (vector-move-left! compile-lines 0 compile-count bigger 0)
      (set! compile-lines bigger)))
  (vector-set! compile-lines compile-count line)
  (set! compile-count (+ compile-count 1)))

(define (compile-run! root command)
  (set! compile-root root)
  (set! compile-command command)
  (hash-set! compile-history root
             (cons command (delete command (hash-ref compile-history root '()))))
  (set! compile-lines (make-vector 64 ""))
  (set! compile-count 0)
  (set! compile-at -1)
  (set! compile-running? #t)
  (set! compile-started (now-ms))
  (output-buffer compile-buffer)
  (output-clear compile-buffer)
  (output-append compile-buffer (string-append (abbreviate root) " $ " command "\n"))
  (output-buffer compile-buffer #t)
  (let ((token (list #t)))
    (set! compile-waiting token)
    (with-environment root
      (lambda (vars)
        (when (eq? token compile-waiting)
          (set! compile-waiting #f)
          (set! compile-started (now-ms))
          (apply process-start compile-process
                 (environment-command
                  vars (list "sh" "-c" (string-append "cd " (shell-quote root)
                                                      " && exec 2>&1 </dev/null && " command)))))))
    (when compile-waiting
      (output-append compile-buffer "[waiting for the project's tools]\n"))))

(define-command (compile)
  "Run a build or test command in the project (the nearest folder with .git
or .jj) on the *compile* page. Offers the project's earlier commands and
what its files suggest; write any other and press Enter (Alt+Enter takes
the text as written)."
  (let* ((root (if (and compile-root (string=? (current-buffer-name) compile-buffer))
                   compile-root         ; from its own page: the same project
                   (let ((repo (repository-of (current-directory*))))
                     (if repo (car repo) (current-directory*)))))
         (choices (delete-duplicates (append (hash-ref compile-history root '()) (compile-guesses root))))
         (r (pick (string-append "Run in " (abbreviate root)) 'mode 'orderless 'free #t
                  'items (map (lambda (c) (candidate c c)) choices))))
    (let ((command (cond ((string? r) r)
                         ((and (pair? r) (eq? (car r) 'input)) (cadr r))
                         (else #f))))
      (when (and command (not (string=? (string-trim-both command) "")))
        (compile-run! root command)))))

(define-command (check-config)
  "Load your init.scm in a separate Hubert without a window and show on the
*compile* page what is wrong with it. The Hubert you work in stays as it
is. Use it after changing init.scm or a file it loads, before you start
Hubert again."
  (let* ((dir (string-append (or (getenv "XDG_CONFIG_HOME") (string-append (home-directory) "/.config"))
                             "/hubert"))
         (self (false-if-exception (readlink "/proc/self/exe")))
         ;; Replaced by a newer one while it runs: that one, from PATH.
         (program (if (and self (file-exists? self)) self "hubert")))
    (if (file-exists? (string-append dir "/init.scm"))
        (compile-run! dir (string-append (shell-quote program) " --check-config"))
        (message "There is no ~a/init.scm" (abbreviate dir)))))

(define-command (compile-again)
  "Run the last compile command again."
  (if compile-command
      (compile-run! compile-root compile-command)
      (compile)))

(define-command (compile-stop-or-copy)
  "Ctrl+C on the *compile* page: copy the selection if there is one, else
stop the command."
  (let ((sel (assq 'selection (editor-context))))
    (cond ((and sel (string? (cadr sel)) (not (string=? (cadr sel) ""))) (copy))
          (compile-waiting
           (set! compile-waiting #f)
           (set! compile-running? #f)
           (output-append compile-buffer "[stopped]\n"))
          (compile-running? (process-stop compile-process))
          (else (message "Compile: nothing running")))))

(define-command (compile-goto)
  "Go to the file and line named on this line of the *compile* page."
  (let* ((l (assq 'line-text (editor-context)))
         (at (and l compile-root (compile-location (cadr l)))))
    (if at (apply open-file at) (message "No file:line on this line"))))

(define (set-places! root lines)
  "Make F8 and Shift+F8 walk the file:line places in LINES (strings),
relative paths from ROOT. The *compile* and *problems* pages call this."
  (set! compile-root root)
  (set! compile-lines (list->vector lines))
  (set! compile-count (length lines))
  (set! compile-at -1))

(define (compile-step! direction)
  (let loop ((i (+ compile-at direction)))
    (cond ((or (< i 0) (>= i compile-count))
           (message "No more places in *compile*"))
          ((compile-location (vector-ref compile-lines i))
           => (lambda (at)
                (set! compile-at i)
                (message "~a" (string-trim-both (vector-ref compile-lines i)))
                (apply open-file at)))
          (else (loop (+ i direction))))))

(define-command (next-error)
  "Go to the next file:line the *compile* page names."
  (compile-step! 1))

(define-command (previous-error)
  "Go to the previous file:line the *compile* page names."
  (compile-step! -1))

(add-hook! 'process-output
  (lambda (id line)
    (when (= id compile-process)
      (compile-push-line! line)
      (output-append compile-buffer (string-append line "\n")))))

(add-hook! 'process-exit
  (lambda (id code)
    (when (= id compile-process)
      (set! compile-running? #f)
      (let* ((secs (/ (- (now-ms) compile-started) 1000.0))
             (how (cond ((not code) "stopped")
                        ((zero? code) "done")
                        (else (format "exit ~a" code))))
             (line (format "[~a in ~a s]" how (/ (round (* secs 10)) 10))))
        (output-append compile-buffer (string-append line "\n"))
        (message "~a: ~a" compile-command line)))))

(define-keymap compile-map)
(bind-all! compile-map
  "Enter" 'compile-goto
  "Ctrl+KeyC" 'compile-stop-or-copy
  "KeyG" 'compile-again)
(set-buffer-keymap! compile-buffer 'compile-map)

(bind-all! global-map
  "Alt+KeyC" 'compile
  "F8" 'next-error
  "Shift+F8" 'previous-error)
