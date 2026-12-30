;;; shell.scm: the shell page, *shell*: write a command after the prompt
;;; and Enter runs it with sh in the page's folder; its output goes in
;;; above. Built on the output-buffer and process primitives, with a
;;; keymap of its own for that one buffer (set-buffer-keymap!).
;;;
;;; Output arrives in whole lines (a program waiting for input on the same
;;; line shows its question once you answer). While a command runs, what
;;; you type and send with Enter goes to its input.

(define shell-buffer "*shell*")
(define shell-process 4712)             ; the agent is 4711
(define shell-folder #f)                ; where commands run; #f until opened
(define shell-running? #f)
(define shell-waiting #f)               ; a fresh pair until the environment is there
(define shell-history '())              ; newest first

(define (shell-quote s)
  ;; S in single quotes for sh.
  (string-append "'" (string-join (string-split s #\') "'\\''") "'"))

(define (shell-prompt!)
  (output-append shell-buffer (string-append (abbreviate shell-folder) " $ ")))

(define (shell-page!)
  (unless shell-folder
    (set! shell-folder (current-directory*))
    (output-buffer shell-buffer)
    (output-input shell-buffer)
    (shell-prompt!)))

(define-command (shell)
  "Turn to the *shell* page, which runs commands with sh: write one after
the prompt and press Enter. It starts in the folder you are looking at;
cd changes it."
  (shell-page!)
  (output-buffer shell-buffer #t)
  (goto-char 1000000000))

(define (shell-cd! arg)
  (let* ((home (home-directory))
         (target (cond ((or (string=? arg "") (string=? arg "~")) home)
                       ((string-prefix? "~/" arg) (string-append home (substring arg 1)))
                       ((string-prefix? "/" arg) arg)
                       (else (string-append shell-folder "/" arg))))
         (real (false-if-exception (canonicalize-path target))))
    (if (and real (file-is-directory? real))
        (set! shell-folder real)
        (output-append shell-buffer (format "cd: no folder ~a\n" arg)))))

(define (shell-run! command)
  (set! shell-running? #t)
  (let ((token (list #t)) (folder shell-folder))
    (set! shell-waiting token)
    (with-environment folder
      (lambda (vars)
        (when (eq? token shell-waiting)
          (set! shell-waiting #f)
          (apply process-start shell-process
                 (environment-command
                  vars (list "sh" "-c" (string-append "cd " (shell-quote folder)
                                                      " && exec 2>&1 && " command)))))))
    (when shell-waiting
      (output-append shell-buffer "[waiting for the project's tools]\n"))))

(define-command (shell-enter)
  "Enter on the *shell* page: run the command after the prompt, or send
the line to the command that is running."
  (let ((text (output-take-input shell-buffer)))
    (output-append shell-buffer "\n")
    (cond (shell-waiting (message "Shell: still waiting for the project's tools (Ctrl+C gives up)"))
          (shell-running?
           (process-send shell-process (string-append text "\n")))
          (else
           (let ((command (string-trim-both text)))
             (unless (string=? command "")
               (set! shell-history (cons command (delete command shell-history))))
             (cond ((string=? command "") (shell-prompt!))
                   ((or (string=? command "cd") (string-prefix? "cd " command))
                    (shell-cd! (string-trim-both (substring command 2)))
                    (shell-prompt!))
                   (else (shell-run! command))))))))

(define-command (shell-stop-or-copy)
  "Ctrl+C on the *shell* page: copy the selection if there is one, else
stop the command that is running."
  (let ((sel (assq 'selection (editor-context))))
    (cond ((and sel (string? (cadr sel)) (not (string=? (cadr sel) ""))) (copy))
          (shell-waiting
           (set! shell-waiting #f)
           (set! shell-running? #f)
           (output-append shell-buffer "[stopped]\n")
           (shell-prompt!))
          (shell-running? (process-stop shell-process))
          (else (message "Shell: nothing running")))))

(define-command (shell-history-pick)
  "Pick an earlier command of the *shell* page and put it after the prompt."
  (if (null? shell-history)
      (message "Shell: no commands yet")
      (let ((c (pick "Command" 'mode 'orderless 'items (map (lambda (c) (candidate c c)) shell-history))))
        (when c (goto-char 1000000000) (insert c)))))

(add-hook! 'process-output
  (lambda (id line)
    (when (= id shell-process)
      (output-append shell-buffer (string-append line "\n")))))

(add-hook! 'process-exit
  (lambda (id code)
    (when (= id shell-process)
      (set! shell-running? #f)
      (cond ((not code) (output-append shell-buffer "[stopped]\n"))
            ((not (zero? code)) (output-append shell-buffer (format "[exit ~a]\n" code))))
      (shell-prompt!))))

(define-keymap shell-map)
(bind-all! shell-map
  "Enter" 'shell-enter
  "Ctrl+KeyC" 'shell-stop-or-copy
  "Ctrl+KeyR" 'shell-history-pick)
(set-buffer-keymap! shell-buffer 'shell-map)

(bind! global-map "Alt+KeyS" 'shell)
