;;; programs.scm -- programs are commands.
;;;
;;; (define-program 'firefox "firefox" "The web browser") makes the command
;;; firefox, which starts the program on its own, outside Hubert (closing
;;; Hubert leaves it running); its window opens where the window manager
;;; puts new windows. Like any command it is in the command palette, takes
;;; a key and can be run by name. Programs are not read from .desktop
;;; files: a short programs.scm (Schemium ships one beside its home.scm,
;;; your own go in your private one) says which there are. The programs
;;; command picks among them only; Schemium's Super+O runs it in a window
;;; of its own (hubert --run programs).

(define-option terminal "foot"
  "The terminal for programs that need one (define-program with
#:terminal #t).")

(define (start-program command)
  "Run the shell COMMAND detached from Hubert."
  (system* "sh" "-c" (string-append "(" command ") </dev/null >/dev/null 2>&1 &")))

(define *programs* '())               ; names, the latest first

(define* (define-program name command doc #:key terminal)
  "Define the command NAME (a symbol) that starts the shell COMMAND, in
(option 'terminal) when TERMINAL is true. DOC says what the program is."
  (register-command!
   name doc
   (lambda ()
     (start-program (if terminal (string-append (option 'terminal) " -e " command) command))
     (message "Started ~a" name))
   'scheme '() 'ask)
  (unless (memq name *programs*)
    (set! *programs* (cons name *programs*))))

(define-command (programs)
  "Pick a program (one made by define-program) and start it."
  (let ((r (pick "Program" 'mode 'orderless
                 'items (map (lambda (name)
                               (let ((c (find-command name)))
                                 (candidate (string-append (symbol->string name) "  "
                                                           (first-sentence (command-doc c)))
                                            name
                                            (or (shortest-key name) ""))))
                             (reverse *programs*)))))
    (when r (run-command r))))
