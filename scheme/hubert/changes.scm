;;; changes.scm: the *changes* page, a porcelain for git and jj built from
;;; the same pieces as everything else: an output buffer, a keymap of its
;;; own (set-buffer-keymap!), the cursor's line from editor-context, and
;;; the programs themselves. Commit messages are written in Hubert through
;;; `hubert --wait`, the editor git and jj start.
;;;
;;; The page shows the repository of the folder you are looking at: jj when
;;; it has a .jj folder (also beside .git), else git. A line of the page is
;;; what the program printed (git status --porcelain, jj diff --summary),
;;; so the page reads like the command line.

(use-modules (ice-9 popen) (ice-9 rdelim) (ice-9 regex))

(define changes-buffer "*changes*")
(define changes-process 4713)
(define changes-root #f)
(define changes-vcs #f)                 ; 'git or 'jj
(define changes-output '())             ; lines of the running command, newest first
(define changes-after #f)               ; what to do when it ends

(define (sh-lines dir command . quiet)
  ;; The lines COMMAND prints (stderr too, unless QUIET is #t) run by sh in
  ;; DIR, and its exit code.
  (let* ((port (open-pipe* OPEN_READ "sh" "-c"
                           (string-append "cd " (shell-quote dir)
                                          (if (and (pair? quiet) (car quiet)) " && exec 2>/dev/null && " " && exec 2>&1 && ")
                                          command)))
         (_ (set-port-encoding! port "UTF-8"))
         (lines (let loop ((acc '()))
                  (let ((l (read-line port)))
                    (if (eof-object? l) (reverse acc) (loop (cons l acc))))))
         (status (close-pipe port)))
    (values lines (status:exit-val status))))

(define (repository-of dir)
  ;; (root . vcs) for the nearest folder up from DIR with .jj or .git.
  (let loop ((d dir))
    (cond ((file-exists? (string-append d "/.jj")) (cons d 'jj))
          ((file-exists? (string-append d "/.git")) (cons d 'git))
          ((or (string=? d "/") (string=? d "")) #f)
          (else (loop (path-parent d))))))

(define (hubert-editor)
  ;; What git and jj run to edit a message: this Hubert, waiting.
  (string-append (shell-quote (readlink "/proc/self/exe")) " --wait"))

;;; ----- what each program says ---------------------------------------------

(define (changes-header)
  (case changes-vcs
    ((git) (let-values (((l _) (sh-lines changes-root "git status --porcelain=v1 -b" #t)))
             (if (pair? l) (string-append "git " (substring (car l) 3)) "git")))
    ((jj) (let-values (((l _) (sh-lines changes-root
                                        "jj --no-pager --color never log --no-graph -r @ -T 'change_id.shortest(8) ++ \" \" ++ if(description, description.first_line(), \"(no description)\")'" #t)))
            (string-append "jj @ " (string-join l " "))))))

(define (changes-lines)
  (case changes-vcs
    ((git) (let-values (((l _) (sh-lines changes-root "git status --porcelain=v1 --untracked-files=all" #t)))
             l))
    ((jj) (let-values (((l _) (sh-lines changes-root "jj --no-pager --color never diff --summary" #t)))
            l))))

(define (changes-keys)
  (case changes-vcs
    ((git) "Keys: Enter open  s stage  u unstage (Shift: all)  d diff  c commit  p push  l log  g again")
    ((jj) "Keys: Enter open  d diff  c describe  n new  p push  l log  g again")))

(define (line-path line)
  ;; The file a line of the page is about, or #f.
  (let ((m (case changes-vcs
             ((git) (string-match "^[ MADRCTU?!]{2} (.+)$" line))
             ((jj) (string-match "^[MADRC] (.+)$" line))
             (else #f))))
    (and m
         (let* ((p (match:substring m 1))
                (arrow (string-contains p " -> ")))
           (if arrow (substring p (+ arrow 4)) p)))))

;;; ----- the page -----------------------------------------------------------

(define (changes-render! . line)
  ;; Fill the page again; the cursor goes to LINE, else stays on its line
  ;; number.
  (let* ((here (if (pair? line)
                   (car line)
                   (let ((c (assq 'cursor (editor-context)))) (if c (cadr c) 3))))
         (lines (append (list (string-append (abbreviate changes-root) "   " (changes-header))
                              (changes-keys)
                              "")
                        (let ((l (changes-lines)))
                          (if (null? l) (list "(no changes)") l)))))
    (output-clear changes-buffer)
    (output-append changes-buffer (string-join lines "\n"))
    (goto-char (let loop ((ls lines) (n (min here (- (length lines) 1))) (pos 0))
                 (if (zero? n) pos (loop (cdr ls) (- n 1) (+ pos 1 (string-length (car ls)))))))))

(define (current-buffer-name)
  (let ((n (assq 'name (editor-context)))) (if n (cadr n) "")))

(define-command (vc)
  "Show the changes of the repository you are looking at (git or jj) on the
*changes* page, with keys to stage, diff, commit and push."
  (let ((repo (if (and changes-root (member (current-buffer-name) changes-pages))
                   (cons changes-root changes-vcs) ; from its own pages: the same one
                   (repository-of (current-directory*)))))
    (if (not repo)
        (message "No git or jj repository here")
        (begin
          (set! changes-root (car repo))
          (set! changes-vcs (cdr repo))
          (output-buffer changes-buffer #t)
          (changes-render! 3)))))

(define changes-pages (list changes-buffer "*diff*" "*log*"))

(define (changes-here)
  ;; The file on the cursor's line, or #f on a heading line.
  (let ((l (assq 'line-text (editor-context))))
    (and l (line-path (cadr l)))))

(define (changes-run! command . after)
  ;; Run COMMAND in the repository without waiting; then refresh the page
  ;; and show its last line (or what AFTER does with its lines).
  (set! changes-output '())
  (set! changes-after (if (pair? after) (car after) #f))
  (message "~a …" command)
  (process-start changes-process "sh" "-c"
                 (string-append "cd " (shell-quote changes-root) " && exec 2>&1 && " command)))

(add-hook! 'process-output
  (lambda (id line)
    (when (= id changes-process)
      (set! changes-output (cons line changes-output)))))

(add-hook! 'process-exit
  (lambda (id code)
    (when (= id changes-process)
      (let ((lines (reverse changes-output)) (after changes-after))
        (set! changes-after #f)
        (if after
            (after lines code)
            (message "~a" (if (pair? lines) (car (last-pair lines)) (if (eqv? code 0) "Done" "Failed"))))
        (when (string=? (current-buffer-name) changes-buffer)
          (changes-render!))))))

(define (changes-sync! command)
  (let-values (((lines code) (sh-lines changes-root command)))
    (unless (eqv? code 0)
      (message "~a" (if (pair? lines) (car (last-pair lines)) "Failed")))
    (changes-render!)))

(define (show-lines buffer lines)
  (output-buffer buffer)
  (output-clear buffer)
  (output-append buffer (string-join lines "\n"))
  (output-buffer buffer #t)
  (goto-char 0))

;;; ----- keys ---------------------------------------------------------------

(define-command (vc-open)
  "Open the file on this line of the *changes* page."
  (let ((p (changes-here)))
    (if p (open-file (string-append changes-root "/" p)) (message "No file on this line"))))

(define (changes-on-file command)
  ;; Run COMMAND with the quoted files of the chosen lines appended (git
  ;; only): the cursor's line, or every line a cursor or selection is on.
  (when (eq? changes-vcs 'git)
    (let ((paths (filter-map line-path (cursor-lines))))
      (if (null? paths)
          (message "Put the cursor on a file")
          (changes-sync! (string-append command " --"
                                        (apply string-append
                                               (map (lambda (p) (string-append " " (shell-quote p)))
                                                    paths))))))))

(define-command (vc-stage)
  "git: stage the file on this line (or on every chosen line)."
  (changes-on-file "git add"))

(define-command (vc-unstage)
  "git: unstage the file on this line (or on every chosen line)."
  (changes-on-file "git restore --staged"))

(define-command (vc-stage-all)
  "git: stage every change."
  (when (eq? changes-vcs 'git) (changes-sync! "git add -A")))

(define-command (vc-unstage-all)
  "git: unstage everything."
  (when (eq? changes-vcs 'git) (changes-sync! "git reset -q")))

(define-command (vc-diff)
  "The diff of the file on this line, or of everything on a heading line,
on the *diff* page."
  (let* ((p (changes-here))
         (file (if p (string-append " -- " (shell-quote p)) ""))
         (line (assq 'line-text (editor-context)))
         (untracked? (and p line (string-prefix? "??" (cadr line)))))
    (let-values (((lines _) (sh-lines changes-root
                                      (case changes-vcs
                                        ((git) (if untracked?
                                                   (string-append "git --no-pager diff --no-color --no-index -- /dev/null "
                                                                  (shell-quote p))
                                                   (string-append "git --no-pager diff --no-color HEAD" file)))
                                        ((jj) (string-append "jj --no-pager --color never diff --git" file))))))
      (show-lines "*diff*" (if (null? lines) (list "(no diff)") lines)))))

(define-command (vc-commit)
  "git: commit what is staged; jj: describe the working copy. The message
is written in Hubert; save and close it to finish."
  (case changes-vcs
    ((git) (changes-run! (string-append "GIT_EDITOR=" (shell-quote (hubert-editor)) " git commit")))
    ((jj) (changes-run! (string-append "JJ_EDITOR=" (shell-quote (hubert-editor)) " jj describe")))))

(define-command (vc-new)
  "jj: start a new change on top of the working copy."
  (when (eq? changes-vcs 'jj)
    (changes-sync! "jj new")))

(define-command (vc-push)
  "Push: git push, or jj git push."
  (changes-run! (case changes-vcs ((git) "git push") ((jj) "jj git push"))))

(define-command (vc-log)
  "The recent history on the *log* page."
  (let-values (((lines _) (sh-lines changes-root
                                    (case changes-vcs
                                      ((git) "git --no-pager log --graph --oneline --decorate -50")
                                      ((jj) "jj --no-pager --color never log -n 50")))))
    (show-lines "*log*" lines)))

(define-command (vc-refresh)
  "Read the repository again."
  (changes-render!))

(define-keymap vc-map)
(bind-all! vc-map
  "Enter" 'vc-open
  "KeyS" 'vc-stage
  "KeyU" 'vc-unstage
  "Shift+KeyS" 'vc-stage-all
  "Shift+KeyU" 'vc-unstage-all
  "KeyD" 'vc-diff
  "KeyC" 'vc-commit
  "KeyN" 'vc-new
  "KeyP" 'vc-push
  "KeyL" 'vc-log
  "KeyG" 'vc-refresh)
(set-buffer-keymap! changes-buffer 'vc-map)

(bind! global-map "Alt+KeyG" 'vc)
