;;; shell.scm: shell pages, *shell*, *shell 2* ...: a Bash each, on a
;;; terminal of its own (app/src/pty.rs). Write a command after the prompt
;;; and Enter runs it; what it writes goes in above, in its colours. The
;;; page is an output buffer with a keymap of its own (set-buffer-keymap!).
;;;
;;; One Bash runs all the commands of a page, so variables, aliases, cd and
;;; jobs are as in any terminal. It reads shell.bash at its start, gets each
;;; command on a pipe (shell-command) and answers with the hook shell-event:
;;; prompt (a command ended), complete, and what Rust sees at the terminal:
;;; keys or secret (the program takes the keys itself now), line (it does
;;; not any more), full-screen (it waits for a real terminal).

(use-modules ((ice-9 rdelim) #:select (read-line)))

;;; ----- primitives ----------------------------------------------------------

;; The hook shell-event (ID WHAT DATA) and process-exit answer these.
(define (shell-start id page folder lines program . args)
  "Run PROGRAM, a Bash, on a terminal shown on output buffer PAGE, which
keeps LINES lines."
  (%request (cons* 'shell-start id page folder lines program args)))
(define (shell-command id line . records)
  "Give shell ID the strings RECORDS on descriptor 9 and, unless it is #f,
LINE to run, which reads them; the page does not show it."
  (%request (cons* 'shell-command id line records)))
(define (shell-send id text)
  "Type TEXT to the program running in shell ID."
  (%request (list 'shell-send id text)))
(define (shell-signal id name)
  "Send the signal NAME (INT, TERM, HUP or KILL) to that program."
  (%request (list 'shell-signal id name)))
(define (shell-attach id terminal)
  "Show the program that waits for a whole screen in TERMINAL (a command
that takes -e PROGRAM); #f ends it."
  (%request (list 'shell-attach id terminal)))
(define (shell-stop id)
  "End shell ID and what runs in it."
  (%request (list 'shell-stop id)))
(define (shell-output id)
  "What the last command of shell ID wrote."
  (%query (list 'shell-output id)))

;;; ----- options -------------------------------------------------------------

(define-option shell-program "bash"
  "The Bash that shell pages run.")

(define-option shell-lines 100000
  "How many lines a shell page keeps.")

(define-option shell-history-size 10000
  "How many commands the shell pages remember, over restarts.")

(define-option shell-full-screen 'ask
  "What a full-screen program (htop, vim) in a shell page does: 'ask waits
for Enter to show it in the terminal of the option terminal, 'open shows it
there at once."
  '(ask open))

(define-option shell-variables
  '(("PAGER" . "cat") ("GIT_PAGER" . "cat") ("MANPAGER" . "cat") ("SYSTEMD_PAGER" . "cat")
    ("EDITOR" . hubert) ("VISUAL" . hubert))
  "Variables set in every shell page, after ~/.bashrc: the page scrolls and
searches itself, so programs need no pager, and hubert as a value is this
Hubert, waiting until you close the file.")

;; BUSY: #f at the prompt, else when the command began (now-ms). WAITING: a
;; fresh pair while a command waits for the project's tools. HELD: the
;; full-screen program that waits. VARS: what the project's environment has
;; set in Bash. WALK: where the arrows are in the history. COMPLETING: what
;; a completion was asked for. TOLD?: you know that the program has the keys.
(define-record-type shell-page
  (fields id name window (mutable folder) (mutable busy) (mutable waiting) (mutable command)
          (mutable held) (mutable vars) (mutable walk) (mutable completing) (mutable ended?)
          (mutable told?)))

(define shell-pages '())
(define shell-next-process 5000)        ; other files have fixed numbers below

(define (shell-quote s)
  ;; S in single quotes for sh.
  (string-append "'" (string-join (string-split s #\') "'\\''") "'"))

(define (shell-page-of id)
  (find (lambda (s) (= (shell-page-id s) id)) shell-pages))

(define (shell-in w)
  (find (lambda (s) (eqv? (shell-page-window s) w)) shell-pages))

(define (shell-here)
  ;; The shell whose page you look at, or #f.
  (let ((s (shell-in (window-id))))
    (and s (equal? (shell-page-name s) (current-buffer-name)) s)))

(define-syntax with-shell
  ;; Commands of the pages' keys.
  (syntax-rules ()
    ((_ (s) body ...)
     (let ((s (shell-here)))
       (if s (begin body ...) (message "Not a shell page (Alt+S turns to one)"))))))

;;; ----- pages --------------------------------------------------------------

(define (shell-start! s)
  ;; Bash for page S, in its folder.
  (shell-page-busy-set! s (now-ms))
  (shell-page-ended?-set! s #f)
  (shell-page-vars-set! s '())
  (shell-page-command-set! s "")
  (output-folder (shell-page-name s) (shell-page-folder s))
  (shell-start (shell-page-id s) (shell-page-name s) (shell-page-folder s) (option 'shell-lines)
               (option 'shell-program) "--noediting" "--rcfile" (%query '(shell-script)) "-i")
  (shell-command (shell-page-id s) #f (shell-variable-settings)))

(define (shell-open! w folder)
  ;; A new page with a shell in FOLDER.
  (let* ((taken (map shell-page-name shell-pages))
         (name (let loop ((n 1))
                 (let ((name (if (= n 1) "*shell*" (format "*shell ~a*" n))))
                   (if (member name taken) (loop (+ n 1)) name))))
         (s (make-shell-page shell-next-process name w folder #f #f "" #f '() #f #f #f #f)))
    (set! shell-next-process (+ shell-next-process 1))
    (set! shell-pages (cons s shell-pages))
    (set-buffer-keymap! name 'shell-map)
    (output-buffer name #t)
    (shell-start! s)
    s))

(define-command (shell)
  "Focus a shell window in the current folder, opening one if needed."
  (%request (list 'shell-window (current-directory*) #f)))

(define-command (shell-new)
  "Open a fresh shell window in the current folder."
  (%request (list 'shell-window (current-directory*) #t)))

;; Only the new window creates a page. An existing window just gets focus.
(add-hook! 'shell-window-open
  (lambda (folder)
    (let ((w (window-id)))
      (when (and w (not (shell-in w))) (shell-open! w folder)))))

(define (shell-confirm-close s quit?)
  ;; Don't stop Bash until the window really closes: discarding other
  ;; unsaved buffers can still be cancelled.
  (when (and (or (not (shell-page-busy s))
                 (confirm (format "~a is still running." (shell-page-command s))
                          "Closing the page ends it." "Close"))
             (memq s shell-pages))
    (%request (list 'shell-close-confirmed (shell-page-name s) quit?))))

(define-command (shell-close)
  "Close this shell page and its shell; asks if a command is running."
  (with-shell (s) (shell-confirm-close s #f)))

(add-hook! 'shell-confirm-close
  (lambda (name quit?)
    (let ((s (shell-in (window-id))))
      (when (and s (equal? name (shell-page-name s))) (shell-confirm-close s quit?)))))

(add-hook! 'shell-window-closed
  (lambda (w)
    ;; Rust drops the PTY. Never send a stop request from a dead window.
    (let ((s (shell-in w)))
      (when s
        (shell-page-waiting-set! s #f)
        (set-buffer-keymap! (shell-page-name s) #f)
        (set! shell-pages (delq s shell-pages))))))

;;; ----- history ------------------------------------------------------------

(define shell-history #f)               ; newest first; #f until it is needed

(define (shell-history-file)
  (string-append (or (getenv "XDG_STATE_HOME") (string-append (home-directory) "/.local/state"))
                 "/hubert/shell-history"))

(define (shell-file-lines path)
  (or (false-if-exception
       (call-with-input-file path
         (lambda (p)
           (let loop ((acc '()))
             (let ((l (read-line p))) (if (eof-object? l) (reverse acc) (loop (cons l acc))))))
         #:encoding "UTF-8"))
      '()))

(define (shell-recall)
  "The commands of the shell pages, newest first. A line of the file is one
as a Scheme string; without the file they start with Bash's own history."
  (unless shell-history
    (let* ((file (shell-history-file))
           (mine (filter-map (lambda (l) (let ((x (false-if-exception (read (open-input-string l)))))
                                           (and (string? x) x)))
                             (shell-file-lines file)))
           (all (if (file-exists? file)
                    mine
                    (filter (lambda (l) (not (or (string-null? l) (string-prefix? "#" l))))
                            (shell-file-lines (string-append (home-directory) "/.bash_history")))))
           (seen (make-hash-table)))
      (set! shell-history
            (shell-first (filter (lambda (c) (and (not (hash-ref seen c)) (hash-set! seen c #t))) (reverse all))
                         (option 'shell-history-size)))
      ;; Written anew once it is twice as long as what counts.
      (when (or (not (file-exists? file)) (> (length mine) (* 2 (option 'shell-history-size))))
        (shell-write-history! file O_TRUNC (reverse shell-history)))))
  shell-history)

(define (shell-first l n) (if (> (length l) n) (take l n) l))

(define (shell-write-history! file how commands)
  ;; HOW: O_TRUNC or O_APPEND.
  (false-if-exception
   (begin
     (system* "mkdir" "-p" (path-parent file))
     (let ((p (open file (logior O_WRONLY O_CREAT how) #o600)))
       (set-port-encoding! p "UTF-8")
       (for-each (lambda (c) (write c p) (display "\n" p)) commands)
       (close-port p)))))

(define (shell-remember! command)
  ;; As Bash can: not a command that starts with a space.
  (unless (string-prefix? " " command)
    (let ((old (shell-recall)))
      (unless (and (pair? old) (string=? (car old) command))
        (set! shell-history (cons command (delete command old)))
        (shell-write-history! (shell-history-file) O_APPEND (list command))))))

(define (shell-walk! s older?)
  ;; The next older or newer command that starts as what you typed.
  (let* ((input (output-typed (shell-page-name s)))
         (text (and input (car input)))
         (at (and input (cadr input)))
         (line-break (and at (if older?
                                 (string-index text #\newline 0 at)
                                 (string-index text #\newline at)))))
    (if (or (not at) line-break (shell-page-busy s))
        (if older? (move-up) (move-down))
        ;; WALK: (typed shown newer older).
        (let* ((walk (shell-page-walk s))
               (walk (if (and walk (string=? (cadr walk) text)) walk (list text text '() (shell-recall)))))
          (let loop ((newer (caddr walk)) (older (cadddr walk)))
            (let ((from (if older? older newer)))
              (if (null? from)
                  (unless older?
                    (shell-page-walk-set! s #f)
                    (output-set-input (shell-page-name s) (car walk)))
                  (let* ((c (car from))
                         (newer (if older? (cons c newer) (cdr newer)))
                         (older (if older? (cdr older) (cons c older))))
                    (if (and (string-prefix? (car walk) c) (not (string=? c text)))
                        (begin
                          (shell-page-walk-set! s (list (car walk) c newer older))
                          (output-set-input (shell-page-name s) c))
                        (loop newer older))))))))))

(define-command (shell-previous)
  "Up on a shell page: the command before, of those that start with what
you typed; in the output, the line above."
  (with-shell (s) (shell-walk! s #t)))

(define-command (shell-next)
  "Down on a shell page: the command after; in the output, the line below."
  (with-shell (s) (shell-walk! s #f)))

(define-command (shell-history-pick)
  "Pick an earlier command and put it after the prompt."
  (with-shell (s)
    (let ((typed (output-typed (shell-page-name s))))
      (if (null? (shell-recall))
          (message "Shell: no commands yet")
          (let ((c (pick "Command" 'mode 'orderless 'text (if typed (string-trim-both (car typed)) "")
                         'items (map (lambda (c) (candidate (string-join (string-split c #\newline) " ⏎ ") c))
                                     (shell-recall)))))
            (when c (output-set-input (shell-page-name s) c)))))))

;;; ----- running commands ---------------------------------------------------

(define (shell-variable-settings)
  (string-concatenate
   (map (lambda (v)
          (format "export ~a=~a\n" (car v) (shell-quote (if (eq? (cdr v) 'hubert) (hubert-editor) (cdr v)))))
        (option 'shell-variables))))

(define (shell-variables-script s vars)
  ;; Bash code that takes S from its last project's variables to VARS
  ;; ("NAME=VALUE" ...).
  (define (name v) (substring v 0 (string-index v #\=)))
  (let* ((vars (filter (lambda (v) (string-match "^[A-Za-z_][A-Za-z_0-9]*=" v)) vars))
         (old (shell-page-vars s)))
    (if (equal? vars old)
        ""
        (begin
          (shell-page-vars-set! s vars)
          (string-concatenate
           (append
            (map (lambda (v)
                   (let ((own (getenv (name v))))
                     (if own
                         (format "export ~a=~a\n" (name v) (shell-quote own))
                         (format "unset ~a\n" (name v)))))
                 old)
            (map (lambda (v)
                   (format "export ~a=~a\n" (name v)
                           (shell-quote (substring v (+ 1 (string-length (name v))) (string-length v)))))
                 vars)))))))

;; What Bash is told to do with the two records it gets: at the top level,
;; not in a function, so that declare and return mean what they say.
(define shell-run-line
  (string-append " IFS= read -r -d '' -u 9 __hubert_vars; IFS= read -r -d '' -u 9 __hubert_command;"
                 " eval \"$__hubert_vars\"; __hubert_start; eval \"$__hubert_command\" 9<&-"))

(define (shell-run! s command)
  ;; Run COMMAND, with the tools of the project the page's folder is in.
  (let ((token (list #t)))
    (shell-page-busy-set! s (now-ms))
    (shell-page-command-set! s command)
    (shell-page-waiting-set! s token)
    (with-environment (shell-page-folder s)
      (lambda (vars)
        (when (eq? token (shell-page-waiting s))
          (shell-page-waiting-set! s #f)
          (shell-command (shell-page-id s) shell-run-line (shell-variables-script s vars) command))))
    (when (shell-page-waiting s)
      (output-append (shell-page-name s) "[waiting for the project's tools]\n"))))

(define-command (shell-enter)
  "Enter on a shell page: run the command after the prompt, or send the line
to the program that is running. With the cursor in the output: go to the
file, folder or address there."
  (with-shell (s)
    (let ((name (shell-page-name s)) (input (output-typed (shell-page-name s))))
      (cond ((and input (not (cadr input))) (shell-visit s))
            ((shell-page-ended? s)
             (output-append name "\n")
             (shell-start! s))
            ((shell-page-held s) (shell-show-held! s))
            ((shell-page-waiting s)
             (message "Shell: still waiting for the project's tools (Ctrl+C gives up)"))
            ;; The terminal shows what a program is sent.
            ((shell-page-busy s)
             (shell-send (shell-page-id s) (string-append (output-take-input name #t) "\n")))
            (else
             (let ((command (string-trim-right (output-take-input name))))
               (output-append name "\n")
               (shell-page-walk-set! s #f)
               (unless (string-null? command) (shell-remember! command))
               (shell-run! s command)))))))

(define-command (shell-stop-or-copy)
  "Ctrl+C on a shell page: copy the selection if there is one, else
interrupt the program that is running, else drop what you typed."
  (with-shell (s)
    (let ((sel (assq 'selection (editor-context))) (name (shell-page-name s)))
      (cond ((and sel (string? (cadr sel)) (not (string=? (cadr sel) ""))) (copy))
            ((shell-page-waiting s)
             (shell-page-waiting-set! s #f)
             (output-append name "[stopped]\n")
             ;; An empty command: Bash gives its prompt again.
             (shell-command (shell-page-id s) shell-run-line "" ""))
            ((shell-page-held s)
             (shell-page-held-set! s #f)
             (shell-attach (shell-page-id s) #f))
            ((shell-page-busy s) (shell-send (shell-page-id s) "\x03"))
            (else (output-set-input name ""))))))

(define-command (shell-end-input)
  "Ctrl+D on a shell page: end the input of the program that is running; at
the prompt, as elsewhere."
  (with-shell (s)
    (if (and (shell-page-busy s) (not (shell-page-held s)))
        (shell-send (shell-page-id s) (string-append (output-take-input (shell-page-name s) #t) "\x04"))
        (select-next-occurrence))))

(define-command (shell-suspend)
  "Suspend the program running on this shell page; the commands fg and bg
go on with it."
  (with-shell (s) (shell-send (shell-page-id s) "\x1a")))

(define-command (shell-kill)
  "Kill the program running on this shell page, if Ctrl+C does not end it."
  (with-shell (s)
    (if (shell-page-busy s) (shell-signal (shell-page-id s) 'KILL) (message "Shell: nothing running"))))

(define (shell-show-held! s)
  (shell-page-held-set! s #f)
  (shell-attach (shell-page-id s) (option 'terminal)))

;;; ----- what Bash and the terminal say -------------------------------------

(add-hook! 'shell-event
  (lambda (id what data)
    (let ((s (shell-page-of id)))
      (when s
        (case what
          ((prompt) (shell-at-prompt! s data))
          ((complete) (shell-completed! s data))
          ((secret) (message "~a hides what you type: a password goes to it alone" data))
          ((keys)
           (unless (shell-page-told? s)
             (shell-page-told?-set! s #t)
             (message "~a gets your keys now (Alt and Ctrl+Shift stay Hubert's)" data)))
          ((full-screen)
           (shell-page-held-set! s data)
           (if (eq? (option 'shell-full-screen) 'open)
               (shell-show-held! s)
               (output-append (shell-page-name s)
                              (format "[~a wants the whole screen: Enter shows it in ~a, Ctrl+C ends it]\n"
                                      data (option 'terminal)))))
          ((full-screen-end) (shell-page-held-set! s #f)))))))

(define (shell-at-prompt! s data)
  ;; DATA: the exit status and the folder.
  (let* ((semicolon (string-index data #\;))
         (status (string->number (substring data 0 semicolon)))
         (folder (substring data (+ semicolon 1) (string-length data)))
         (began (shell-page-busy s))
         (command (shell-page-command s)))
    (shell-page-busy-set! s #f)
    (shell-page-held-set! s #f)
    (shell-page-told?-set! s #f)
    (unless (string=? folder (shell-page-folder s))
      (shell-page-folder-set! s folder)
      (output-folder (shell-page-name s) folder))
    (unless (string=? command "")
      (shell-places! s)
      (when (and began (> (- (now-ms) began) 10000) (not (eq? s (shell-here))))
        (message "~a: ~a" command (if (eqv? status 0) "done" (format "exit ~a" status)))))))

(add-hook! 'process-exit
  (lambda (id code)
    (let ((s (shell-page-of id)))
      (when s
        (shell-page-busy-set! s #f)
        (shell-page-held-set! s #f)
        (shell-page-ended?-set! s #t)
        (output-append (shell-page-name s) "[the shell has ended: Enter starts another]\n")))))

;;; ----- files in the output ------------------------------------------------

(define (shell-places! s)
  ;; F8 goes through the file:line places the command wrote, if any.
  (let* ((text (or (shell-output (shell-page-id s)) ""))
         (lines (if (< (string-length text) 200000) (string-split text #\newline) '()))
         (folder (shell-page-folder s)))
    (when (any (lambda (l) (and (string-index l #\:) (compile-location l folder))) (shell-first lines 1000))
      (set-places! folder lines))))

(define (shell-word-at text col)
  ;; The word of TEXT around column COL, without quotes and what a sentence
  ;; puts around it.
  (define (outside? c) (or (char-whitespace? c) (memv c '(#\" #\' #\` #\< #\> #\( #\) #\[ #\] #\{ #\} #\, #\| #\;))))
  (let* ((n (string-length text))
         (from (let loop ((i (min col n))) (if (and (> i 0) (not (outside? (string-ref text (- i 1))))) (loop (- i 1)) i)))
         (to (let loop ((i (min col n))) (if (and (< i n) (not (outside? (string-ref text i)))) (loop (+ i 1)) i))))
    (string-trim-right (substring text from to) (lambda (c) (memv c '(#\: #\. #\!))))))

(define (shell-place text col folders)
  "What TEXT names at column COL: (url ADDRESS), (dir PATH), (file PATH LINE
COL) or #f. Relative names are looked up in FOLDERS."
  (let* ((word (shell-word-at text col))
         (m (string-match "^(.*[^:0-9]):([0-9]+)(:([0-9]+))?(:.*)?$" word))
         (number (lambda (i) (let ((s (and m (match:substring m i)))) (if s (max 0 (- (string->number s) 1)) 0))))
         (look (lambda (name)
                 (any (lambda (d)
                        (let ((p (cond ((string-prefix? "/" name) name)
                                       ((string-prefix? "~/" name)
                                        (string-append (home-directory) (substring name 1 (string-length name))))
                                       (else (string-append d "/" name)))))
                          (and (file-exists? p) p)))
                      folders)))
         (path (and (not (string-null? word))
                    (or (look word) (and m (look (match:substring m 1)))
                        ;; git's a/ and b/
                        (and (string-match "^[ab]/" word) (look (substring word 2 (string-length word))))))))
    (cond ((string-match "^https?://." word) (list 'url word))
          ((not path) #f)
          ((file-is-directory? path) (list 'dir path))
          (else (list 'file path (number 2) (number 4))))))

(define (shell-visit s)
  (let* ((ctx (editor-context))
         (folder (shell-page-folder s))
         (text (cadr (assq 'line-text ctx)))
         (place (shell-place text (caddr (assq 'cursor ctx)) (list folder (project-root folder)))))
    (cond ((not place)
           ;; Nothing under the cursor, but perhaps one place on the line.
           (let ((at (compile-location text folder)))
             (if at (apply open-file at) (message "No file, folder or address here"))))
          ((eq? (car place) 'url) (run-detached "xdg-open" (cadr place)))
          (else (visit place)))))

;;; ----- completion ---------------------------------------------------------

(define (shell-words text)
  "The words of the last command in TEXT without their quotes, the last one
(perhaps empty) being written, and where that starts: (words . start)."
  (let ((n (string-length text)))
    (let loop ((i 0) (words '()) (word '()) (start 0) (mark #f))
      (define (end-word) (if (> i start) (cons (list->string (reverse word)) words) words))
      (if (= i n)
          (cons (reverse (cons (list->string (reverse word)) words)) start)
          (let ((c (string-ref text i)))
            (cond ((and (char=? c #\\) (not (eqv? mark #\')))
                   (if (= (+ i 1) n)
                       (loop n words word start mark)
                       (loop (+ i 2) words (cons (string-ref text (+ i 1)) word) start mark)))
                  (mark (if (char=? c mark)
                             (loop (+ i 1) words word start #f)
                             (loop (+ i 1) words (cons c word) start mark)))
                  ((memv c '(#\" #\')) (loop (+ i 1) words word start c))
                  ((memv c '(#\space #\tab)) (loop (+ i 1) (end-word) '() (+ i 1) #f))
                  ((memv c '(#\| #\& #\; #\( #\` #\newline)) (loop (+ i 1) '() '() (+ i 1) #f))
                  ;; After > and < comes a file, whatever the command is.
                  ((memv c '(#\< #\>)) (loop (+ i 1) '("") '() (+ i 1) #f))
                  (else (loop (+ i 1) words (cons c word) start #f))))))))

(define (shell-escape name)
  ;; The file name NAME as a word for Bash.
  (define (plain? c) (or (char-alphabetic? c) (char-numeric? c) (string-index "/._-+=:,@%~" c)))
  (string-concatenate
   (map (lambda (c) (if (plain? c) (string c) (string #\\ c))) (string->list name))))

(define-command (shell-complete)
  "Tab on a shell page: complete the command, file or argument before the
cursor, with what Bash knows; several choices open a picker."
  (with-shell (s)
    (let* ((input (output-typed (shell-page-name s)))
           (text (and input (cadr input) (substring (car input) 0 (cadr input)))))
      (cond ((not text) (goto-char 1000000000))
            ((shell-page-busy s) (insert "\t"))
            ((string-null? (string-trim-both text)) #f)
            (else
             (let* ((parsed (shell-words text))
                    (words (let loop ((w (car parsed)))
                             ;; NAME=VALUE before the command.
                             (if (and (pair? (cdr w)) (string-match "^[A-Za-z_][A-Za-z_0-9]*=" (car w)))
                                 (loop (cdr w))
                                 w))))
               (shell-page-completing-set! s (list (car input) (cadr input) (cdr parsed) (last words)))
               (apply shell-command (shell-page-id s) " __hubert_complete"
                      (string-join words " ") (number->string (length words)) words)))))))

(define (shell-completed! s data)
  ;; DATA: "0;" or "1;" (no space after it), then the choices, 0x1f
  ;; between them: a / before a file's name, a space before other words.
  (let ((asked (shell-page-completing s))
        (input (output-typed (shell-page-name s)))
        (choices (filter (lambda (c) (> (string-length c) 1))
                         (string-split (substring data 2 (string-length data)) #\x1f))))
    (shell-page-completing-set! s #f)
    (when (and asked input (string=? (car input) (car asked)) (eqv? (cadr input) (cadr asked)))
      (let* ((text (car asked)) (at (cadr asked)) (start (caddr asked)) (word (cadddr asked))
             (space? (char=? (string-ref data 0) #\0))
             (file? (lambda (c) (char=? (string-ref c 0) #\/)))
             ;; A choice may be only what comes after a = or : in the word.
             (stem (let ((i (string-rindex word (lambda (c) (memv c '(#\= #\:)))))) (if i (substring word 0 (+ i 1)) "")))
             (whole (lambda (c)
                      (let ((c (if (file? c) c (string-trim-right c))))
                        (if (string-prefix? word (string-drop c 1)) (string-drop c 1) (string-append stem (string-drop c 1))))))
             (choices (delete-duplicates choices))
             (files? (and (pair? choices) (every file? choices)))
             (put (lambda (new end)
                    (let ((before (string-append (substring text 0 start) (if files? (shell-escape new) new) end)))
                      (output-set-input (shell-page-name s)
                                        (string-append before (substring text at (string-length text)))
                                        (string-length before)))))
             (finish (lambda (c)
                       (let ((new (whole c)))
                         (put new (if (or (string-suffix? "/" new) (string-suffix? "=" new)
                                          (and (not space?) (not (string-suffix? " " c))))
                                      ""
                                      " "))))))
        (cond ((null? choices) (message "No completion for ~a" word))
              ((null? (cdr choices)) (finish (car choices)))
              (else
               (let ((common (fold (lambda (a b) (substring a 0 (string-prefix-length a b)))
                                   (whole (car choices)) (map whole (cdr choices)))))
                 (if (and (> (string-length common) (string-length word)) (string-prefix? word common))
                     (put common "")
                     (let ((c (pick "Complete" 'mode 'orderless
                                    'items (map (lambda (c) (candidate (whole c) c)) choices))))
                       (when c (finish c)))))))))))

;;; ----- keys ---------------------------------------------------------------

(define-keymap shell-map)
(bind-all! shell-map
  "Enter" 'shell-enter
  "Tab" 'shell-complete
  "ArrowUp" 'shell-previous
  "ArrowDown" 'shell-next
  "Ctrl+KeyC" 'shell-stop-or-copy
  "Ctrl+KeyD" 'shell-end-input
  "Ctrl+KeyR" 'shell-history-pick
  "Ctrl+KeyW" 'shell-close)

(bind! global-map "Alt+KeyS" 'shell)
(bind! global-map "Alt+Shift+KeyS" 'shell-new)
