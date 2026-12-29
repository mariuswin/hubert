;;; programs.scm -- programs are commands.
;;;
;;; (define-program 'firefox "firefox" "The web browser") makes the command
;;; firefox, which starts the program on its own, outside Hubert (closing
;;; Hubert leaves it running); its window opens where the window manager
;;; puts new windows. Like any command it is in the command palette, takes
;;; a key and can be run by name. Programs are not read from .desktop
;;; files: a short programs.scm (Schemium ships one beside its home.scm,
;;; your own go in your private one) says which there are.

(define-option terminal "foot"
  "The terminal for programs that need one (define-program with
#:terminal #t).")

(define (start-program command)
  "Run the shell COMMAND detached from Hubert."
  (system* "sh" "-c" (string-append "(" command ") </dev/null >/dev/null 2>&1 &")))

(define* (define-program name command doc #:key terminal)
  "Define the command NAME (a symbol) that starts the shell COMMAND, in
(option 'terminal) when TERMINAL is true. DOC says what the program is."
  (register-command!
   name doc
   (lambda ()
     (start-program (if terminal (string-append (option 'terminal) " -e " command) command))
     (message "Started ~a" name))
   'scheme '() 'ask))
