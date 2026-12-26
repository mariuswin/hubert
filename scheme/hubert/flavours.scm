;;; flavours.scm: whole looks, each a set of options.
;;;
;;; A flavour sets fonts, theme, page and pickers in one go:
;;;
;;;   (set-option! 'flavour 'paper)     ; first thing in init.scm; your
;;;                                     ; own settings after it win
;;;
;;; Define your own with define-flavour; its body runs when it is chosen.

(define *flavours* '())                 ; ((name doc . thunk) ...)

(define-syntax define-flavour
  (syntax-rules ()
    ((_ (name) doc body ...)
     (set! *flavours*
           (append (remp (lambda (f) (eq? (car f) 'name)) *flavours*)
                   (list (cons* 'name doc (lambda () body ...))))))))

(define (load-flavour name)
  (let ((f (assq name *flavours*)))
    (if f ((cddr f)) (error 'flavour "no such flavour" name))))

(define-flavour (hubert)
  "The editor as it comes: sans-serif text, full width, a status line."
  (set-fonts! 'text 'default 'code 'default 'ui 'default 'size 16)
  (set-option! 'light-theme 'light)
  (set-option! 'dark-theme 'dark)
  (set-option! 'theme 'light)
  (set-option! 'measure #f)
  (set-option! 'auto-fill '())
  (set-option! 'render-markup '())
  (set-option! 'status-style 'bar)
  (set-option! 'picker-layout 'bottom)
  (set-option! 'picker-preview 'editor))

(define-flavour (paper)
  "Like a typeset article: a serif face, a centred column of 80
characters with hard wrap in prose files, a quiet running head instead of a status line, floating
pickers."
  (set-fonts! 'text '("NewComputerModern" "Libertinus Serif")
              'code '("Cascadia Code" "Cascadia Mono")
              'ui '("NewComputerModern" "Libertinus Serif")
              'size 19)
  (set-option! 'light-theme 'paper-light)
  (set-option! 'dark-theme 'paper-dark)
  (set-option! 'theme 'paper-light)
  (set-option! 'measure 80)
  (set-option! 'fill-column 80)
  (set-option! 'auto-fill '("md" "markdown" "org" "txt"))
  (set-option! 'render-markup '("md" "markdown" "org"))
  (set-option! 'status-style 'running-head)
  (set-option! 'picker-layout 'floating)
  (set-option! 'picker-preview 'window))

(define-option flavour 'hubert
  "The look: hubert or paper (or one from define-flavour).")

(add-hook! 'option-changed
  (lambda (name value)
    (when (eq? name 'flavour) (load-flavour value))))

(define-command (switch-flavour)
  "Pick a flavour: fonts, theme, page and pickers in one go."
  (let ((r (pick "Flavour" 'mode 'orderless
                 'items (map (lambda (f) (candidate (symbol->string (car f)) (car f) (cadr f)))
                             *flavours*))))
    (when r
      (set-option! 'flavour r)
      (message "Flavour: ~a" r))))
