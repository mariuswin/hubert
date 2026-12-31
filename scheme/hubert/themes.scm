;;; themes.scm: colour schemes.
;;;
;;; A theme is a palette of a dozen colours; `palette->theme` turns it into
;;; colours for the editor and the chrome (pickers, status line, dialogs)
;;; and into faces for the syntax scopes and the file browser. The editor
;;; lays the result over its built-in faces, so a theme only has to say
;;; what it changes.
;;;
;;;   (set-option! 'theme 'nord)                 ; in init.scm
;;;   (define-palette-theme my-dark "My colours." 'dark
;;;     '((bg . "#101010") (fg . "#dddddd") ...))  ; see hubert-dark below
;;;
;;; A theme can also give colours and faces directly:
;;;
;;;   (define-theme my-tweak "Nord with red comments." 'dark
;;;     'inherit 'nord
;;;     'faces '((comment "#ff0000" italic)))
;;;
;;; Colours: background foreground selection cursor scrollbar panel
;;; panel-text border selected title dimmed accent warning status
;;; status-text status-border overlay. Faces: any scope name (keyword,
;;; string, comment, markup.heading.1, ...) or UI face (directory,
;;; symlink, executable, dimmed, header, match), with a colour
;;; string and the flags bold regular italic upright underline strike, or
;;; (bg "#rrggbb").

(define-record-type theme
  (fields name doc kind colors faces))  ; kind: light or dark

(define *themes* '())                   ; in definition order

(define (register-theme! name doc kind . options)
  (let* ((get (lambda (key default) (let ((p (memq key options))) (if p (cadr p) default))))
         (parent (let ((p (get 'inherit #f))) (and p (find-theme p))))
         (colors (append (if parent (theme-colors parent) '()) (get 'colors '())))
         (faces (append (if parent (theme-faces parent) '()) (get 'faces '()))))
    (set! *themes*
          (append (remp (lambda (t) (eq? (theme-name t) name)) *themes*)
                  (list (make-theme name doc kind colors faces))))))

(define (find-theme name)
  (or (find (lambda (t) (eq? (theme-name t) name)) *themes*)
      (error 'theme "no such theme" name)))

(define (all-themes) *themes*)

;; (define-theme name "doc" 'light|'dark 'colors ALIST 'faces LIST ['inherit NAME])
(define-syntax define-theme
  (syntax-rules ()
    ((_ name doc kind option ...) (register-theme! 'name doc kind option ...))))

;;; ----- palettes -----------------------------------------------------------

(define (with-alpha color alpha) (string-append color alpha))

;; PALETTE is an alist of: bg (text background), bg-alt (pickers, status
;; line), border, fg (text), dim (comments, details), accent (cursor,
;; matches), and red orange yellow green blue magenta cyan (syntax).
(define (palette->theme kind palette)
  (define (c key)
    (let ((p (assq key palette)))
      (if p (cdr p) (error 'palette->theme "palette needs a colour" key))))
  (define dark? (eq? kind 'dark))
  (values
    `((background ,(c 'bg))
      (foreground ,(c 'fg))
      (selection ,(with-alpha (c 'accent) (if dark? "55" "40")))
      (cursor ,(c 'accent))
      (scrollbar ,(with-alpha (c 'fg) (if dark? "40" "30")))
      (panel ,(c 'bg-alt))
      (panel-text ,(c 'fg))
      (border ,(c 'border))
      (selected ,(with-alpha (c 'accent) (if dark? "40" "30")))
      (title ,(c 'dim))
      (dimmed ,(c 'dim))
      (accent ,(c 'accent))
      (warning ,(c 'orange))
      (status ,(c 'bg-alt))
      (status-text ,(c 'dim))
      (status-border ,(c 'border))
      (overlay ,(if dark? "#00000070" "#00000020")))
    `(;; the file browser and pickers
      (directory ,(c 'blue) bold)
      (symlink ,(c 'magenta))
      (executable ,(c 'green))
      (dimmed ,(c 'dim))
      (header ,(c 'dim) bold)
      (match ,(c 'accent) bold)
      (diagnostic.error ,(c 'red))
      (diagnostic.warning ,(c 'orange))
      (diagnostic.info ,(c 'accent))
      (diagnostic.hint ,(c 'dim))
      ;; code
      (attribute ,(c 'orange))
      (comment ,(c 'dim) italic)
      (constant ,(c 'blue))
      (constant.numeric ,(c 'blue))
      (constant.character.escape ,(c 'green))
      (constructor ,(c 'orange))
      (function ,(c 'magenta))
      (function.macro ,(c 'blue))
      (keyword ,(c 'red))
      (label ,(c 'orange))
      (namespace ,(c 'orange))
      (operator ,(c 'red))
      (punctuation ,(c 'dim))
      (special ,(c 'blue))
      (string ,(c 'cyan))
      (string.special ,(c 'cyan))
      (tag ,(c 'green))
      (type ,(c 'yellow))
      (type.builtin ,(c 'red))
      (variable.builtin ,(c 'blue))
      (variable.other.member ,(c 'blue))
      (variable.parameter ,(c 'fg))
      ;; prose
      (markup.heading.1 ,(c 'blue) bold)
      (markup.heading.2 ,(c 'blue) bold)
      (markup.heading.3 ,(c 'blue) bold)
      (markup.heading.4 ,(c 'blue) bold)
      (markup.heading.5 ,(c 'blue) bold)
      (markup.heading.6 ,(c 'blue) bold)
      (markup.heading ,(c 'blue) bold)
      (markup.heading.marker ,(c 'dim))
      (markup.link.url ,(c 'accent) underline)
      (markup.link.text ,(c 'accent))
      (markup.link.label ,(c 'accent))
      (markup.link ,(c 'accent))
      (markup.quote ,(c 'dim) italic)
      (markup.list ,(c 'red))
      (markup.raw ,(c 'orange))
      (diff.plus ,(c 'green))
      (diff.minus ,(c 'red))
      (diff.delta ,(c 'orange)))))

;; (define-palette-theme name "doc" 'light|'dark PALETTE ['faces EXTRA])
;; EXTRA faces are laid over the ones the palette gives.
(define-syntax define-palette-theme
  (syntax-rules ()
    ((_ name doc kind palette option ...)
     (let-values (((colors faces) (palette->theme kind palette)))
       (let ((extra (let ((p (memq 'faces (list option ...)))) (if p (cadr p) '()))))
         (register-theme! 'name doc kind 'colors colors 'faces (append faces extra)))))))

;;; ----- the themes ---------------------------------------------------------

(define-palette-theme light "Hubert's light theme (GitHub's colours)." 'light
  '((bg . "#fcfcfa") (bg-alt . "#f3f4f1") (border . "#d0d7de")
    (fg . "#1f2328") (dim . "#6e7781") (accent . "#0969da")
    (red . "#cf222e") (orange . "#953800") (yellow . "#7d4e00") (green . "#116329")
    (blue . "#0550ae") (magenta . "#8250df") (cyan . "#0a3069")))

(define-palette-theme dark "Hubert's dark theme (GitHub's dark colours)." 'dark
  '((bg . "#0d1117") (bg-alt . "#161b22") (border . "#30363d")
    (fg . "#e6edf3") (dim . "#8b949e") (accent . "#58a6ff")
    (red . "#ff7b72") (orange . "#ffa657") (yellow . "#e3b341") (green . "#7ee787")
    (blue . "#79c0ff") (magenta . "#d2a8ff") (cyan . "#a5d6ff")))

(define-palette-theme solarized-light "Solarized, light (Ethan Schoonover's palette)." 'light
  '((bg . "#fdf6e3") (bg-alt . "#eee8d5") (border . "#d9d2bc")
    (fg . "#586e75") (dim . "#93a1a1") (accent . "#268bd2")
    (red . "#dc322f") (orange . "#cb4b16") (yellow . "#b58900") (green . "#859900")
    (blue . "#268bd2") (magenta . "#6c71c4") (cyan . "#2aa198")))

(define-palette-theme solarized-dark "Solarized, dark (Ethan Schoonover's palette)." 'dark
  '((bg . "#002b36") (bg-alt . "#073642") (border . "#0f4a59")
    (fg . "#93a1a1") (dim . "#657b83") (accent . "#268bd2")
    (red . "#dc322f") (orange . "#cb4b16") (yellow . "#b58900") (green . "#859900")
    (blue . "#268bd2") (magenta . "#6c71c4") (cyan . "#2aa198")))

(define-palette-theme gruvbox-dark "Gruvbox, dark (Pavel Pertsev's palette)." 'dark
  '((bg . "#282828") (bg-alt . "#32302f") (border . "#504945")
    (fg . "#ebdbb2") (dim . "#928374") (accent . "#83a598")
    (red . "#fb4934") (orange . "#fe8019") (yellow . "#fabd2f") (green . "#b8bb26")
    (blue . "#83a598") (magenta . "#d3869b") (cyan . "#8ec07c")))

(define-palette-theme nord "Nord (Arctic Ice Studio's palette)." 'dark
  '((bg . "#2e3440") (bg-alt . "#3b4252") (border . "#4c566a")
    (fg . "#d8dee9") (dim . "#7b88a1") (accent . "#88c0d0")
    (red . "#bf616a") (orange . "#d08770") (yellow . "#ebcb8b") (green . "#a3be8c")
    (blue . "#81a1c1") (magenta . "#b48ead") (cyan . "#8fbcbb")))

;; Paper: ink on warm paper, quiet syntax colours, headings in the text's
;; own colour and only a little larger, as in a printed article.
(define (paper-faces ink dim accent)
  `((markup.heading.1 ,ink bold (scale 1.35))
    (markup.heading.2 ,ink bold (scale 1.18))
    (markup.heading.3 ,ink bold (scale 1.06))
    (markup.heading.4 ,ink bold (scale 1.0))
    (markup.heading.5 ,ink bold italic (scale 1.0))
    (markup.heading.6 ,ink italic (scale 1.0))
    (markup.heading ,ink bold)
    (markup.heading.marker ,dim)
    (markup.link.url ,accent)
    (markup.quote ,dim italic)
    (markup.list ,dim)
    (directory ,ink bold)
    (header ,dim italic)))

(define-palette-theme paper-light "Ink on warm paper." 'light
  '((bg . "#fffff8") (bg-alt . "#f6f5ec") (border . "#e3e1d5")
    (fg . "#151515") (dim . "#77756c") (accent . "#2b4f7e")
    (red . "#9b2c2c") (orange . "#8a5a1e") (yellow . "#76651c") (green . "#3d6b35")
    (blue . "#2b4f7e") (magenta . "#6b3f7a") (cyan . "#2f5f63"))
  'faces (paper-faces "#151515" "#77756c" "#2b4f7e"))

(define-palette-theme paper-dark "Light ink on dark, warm paper." 'dark
  '((bg . "#1c1b19") (bg-alt . "#242320") (border . "#3a3833")
    (fg . "#e8e4da") (dim . "#8f8a7e") (accent . "#8fb0d8")
    (red . "#d88c82") (orange . "#d9a66b") (yellow . "#d6c27a") (green . "#a5c48f")
    (blue . "#8fb0d8") (magenta . "#c3a1cf") (cyan . "#8fc2bf"))
  'faces (paper-faces "#e8e4da" "#8f8a7e" "#8fb0d8"))

;;; ----- loading ------------------------------------------------------------

(define (apply-theme name)
  "Show theme NAME without making it the theme option (for previews)."
  (let ((t (find-theme name)))
    (%request (list 'theme (symbol->string name) (theme-colors t) (theme-faces t)))))

(define-option theme 'light
  "The colour scheme: light, dark, solarized-light, solarized-dark,
gruvbox-dark, nord, or one from define-theme / define-palette-theme.")

(define-option light-theme 'light
  "The theme toggle-dark-mode uses for light mode.")

(define-option dark-theme 'dark
  "The theme toggle-dark-mode uses for dark mode.")

(add-hook! 'option-changed
  (lambda (name value)
    (when (eq? name 'theme) (apply-theme value))))

(define (theme-kind-of name) (theme-kind (find-theme name)))

(define-command (load-theme)
  "Pick a colour scheme; the window shows each one as you move, Escape
goes back to the one you had."
  (let* ((old (option 'theme))
         (themes (all-themes))
         (r (pick "Theme" 'mode 'orderless
                  'items (map (lambda (t)
                                (candidate (symbol->string (theme-name t)) (theme-name t)
                                           (format "~a   ~a" (theme-kind t) (theme-doc t))))
                              themes)
                  'initial (let loop ((l themes) (i 0))
                             (cond ((null? l) 0)
                                   ((eq? (theme-name (car l)) old) i)
                                   (else (loop (cdr l) (+ i 1)))))
                  'preview apply-theme
                  'live #t)))
    (if r
        (begin (set-option! 'theme r) (message "Theme: ~a" r))
        (apply-theme old))))

(define-command (toggle-dark-mode)
  "Switch between the light-theme and the dark-theme option."
  (let ((next (if (eq? (theme-kind-of (option 'theme)) 'dark) (option 'light-theme) (option 'dark-theme))))
    (set-option! 'theme next)
    (message "Theme: ~a" next)))

(apply-theme (option 'theme))
