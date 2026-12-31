;;; ui.scm: how the pickers look and what the status line shows.
;;;
;;; Change any of it in ~/.config/hubert/init.scm, e.g.
;;;
;;;   (set-option! 'picker-layout 'floating)
;;;   (set-option! 'picker-preview 'window)
;;;   (set-status-line! 'text '((modified path) message) '(position language))

;;; ----- pickers ------------------------------------------------------------

(define-option picker-layout 'bottom
  "Where pickers appear: 'bottom (under the editor, like vertico) or
'floating (a box near the top of the window, like VS Code's quick open)."
  '(bottom floating))

(define-option picker-preview 'editor
  "How pickers preview the selected entry: 'editor (in the editor itself,
like consult: Alt+. previews, line search follows the selection), 'window
(a pane next to the list that always shows the selected entry) or 'off."
  '(editor window off))

(define (next-choice name)
  (let* ((choices (opt-choices (find-option name)))
         (rest (member (option name) choices)))
    (if (and rest (pair? (cdr rest))) (cadr rest) (car choices))))

(define-command (picker-toggle-layout)
  "Switch pickers between the bottom and the floating layout."
  (set-option! 'picker-layout (next-choice 'picker-layout))
  (message "Pickers: ~a" (option 'picker-layout)))

(define-command (picker-cycle-preview)
  "Switch the picker preview between editor, window (a pane) and off."
  (set-option! 'picker-preview (next-choice 'picker-preview))
  (message "Picker preview: ~a" (option 'picker-preview)))

(define-command (vscode-pickers)
  "Floating pickers with a preview pane, like VS Code."
  (set-option! 'picker-layout 'floating)
  (set-option! 'picker-preview 'window)
  (message "Pickers: floating, preview pane"))

(define-command (emacs-pickers)
  "Pickers under the editor that preview in place, like vertico + consult."
  (set-option! 'picker-layout 'bottom)
  (set-option! 'picker-preview 'editor)
  (message "Pickers: bottom, preview in the editor"))

(define-command (set-option)
  "Pick an option and give it a new value."
  (let ((o (pick "Option" 'mode 'orderless
                 'items (map (lambda (o)
                               (candidate (symbol->string (opt-name o)) o
                                          (format "~s   ~a" (opt-value o) (first-line (opt-doc o)))))
                             (all-options)))))
    (when o
      (let ((v (if (opt-choices o)
                   (pick (format "~a" (opt-name o)) 'mode 'orderless
                         'items (map (lambda (c) (candidate (format "~s" c) c
                                                            (if (equal? c (opt-value o)) "current" "")))
                                     (opt-choices o)))
                   (let ((s (read-string (format "~a (a Scheme value, now ~s)" (opt-name o) (opt-value o)))))
                     (and s (not (string=? s "")) (read (open-input-string s)))))))
        (when v
          (set-option! (opt-name o) v)
          (message "~a = ~s" (opt-name o) v))))))

;; The docstring's first sentence on one line: up to the first ". " (or
;; the end), line breaks read as spaces.
(define (first-sentence s)
  (let* ((flat (string-map (lambda (c) (if (char=? c #\newline) #\space c)) s))
         (end (string-contains flat ". ")))
    (if end (substring flat 0 (+ end 1)) flat)))

(define (first-line s)
  (let loop ((i 0))
    (cond ((= i (string-length s)) s)
          ((char=? (string-ref s i) #\newline) (substring s 0 i))
          (else (loop (+ i 1))))))

;;; ----- the status line ----------------------------------------------------

;; The built-in segments are filled in by the editor every frame. Add your
;; own with define-status-segment, e.g.
;;
;;   (define-status-segment (clock) (date-and-time))
;;   (set-status-line! 'text '((modified path) message) '(clock position))
(set-status-line! 'text
  '((modified path) message)
  '(environment position cursors lines language line-ending wrap encoding))

(set-status-line! 'dired
  '(path message)
  '(marked mode-name))

(set-status-line! 'image
  '(path message)
  '(position size zoom))

;;; ----- the page -----------------------------------------------------------

(define-option measure #f
  "Width of the text column in characters (the width of \"0\"), centred in
the window; #f uses the full width.")

(define-option page-drawing #f
  "A picture at the top of the page, the text column laid over its lower
part: a file name (best a PNG with a transparent background, about 2200
pixels wide and a quarter as high), or #f. It scrolls with the text and
shows only with a measure.")

(define-option page-drawing-in '("md" "markdown" "org" "txt")
  "The files that have page-drawing: a list of extensions, \"/\" for folders.")

(define (send-page-drawing!)
  (let ((file (option 'page-drawing)))
    (%request (list 'page-drawing (and file (expand-home file)) (option 'page-drawing-in)))))

(define-option status-style 'bar
  "What sits around the text: 'bar (a status line at the bottom),
'running-head (a quiet header above the text, like a paper's page header;
messages pass through the bottom margin) or 'none (only the messages)."
  '(bar running-head none))

(define-option fill-column 80
  "Where hard wrap breaks lines, in characters: auto-fill while typing and
fill-paragraph.")

(define-option auto-fill '()
  "File extensions whose lines break at fill-column while you type, e.g.
'(\"md\" \"org\" \"txt\"). Headings, tables and code blocks are left alone.")

(define (send-auto-fill!)
  (%request (list 'auto-fill (option 'fill-column) (option 'auto-fill))))

(add-hook! 'option-changed
  (lambda (name value)
    (case name
      ((fill-column)
       (unless (and (integer? value) (> value 0))
         (error 'fill-column "expected a positive integer" value))
       (send-auto-fill!))
      ((auto-fill)
       (unless (and (list? value) (for-all string? value))
         (error 'auto-fill "expected a list of file extensions" value))
       (send-auto-fill!))
      ((measure)
       (unless (or (not value) (and (integer? value) (> value 0)))
         (error 'measure "expected a positive integer or #f" value))
       (%request (list 'measure value)))
      ((page-drawing)
       (unless (or (not value) (string? value))
         (error 'page-drawing "expected a file name or #f" value))
       (send-page-drawing!))
      ((page-drawing-in)
       (unless (and (list? value) (for-all string? value))
         (error 'page-drawing-in "expected a list of file extensions" value))
       (send-page-drawing!))
      ((status-style) (%request (list 'status-style value))))))

(define (set-running-head! context segments)
  "The running head for CONTEXT (text, dired or image) with status-style
'running-head: a list of segments, as for set-status-line!."
  (set-status-line! (string->symbol (string-append "head:" (symbol->string context))) segments '()))

;; Choose fonts: 'text, 'code and 'ui each take a list of families (the
;; first installed one is used) or 'default; 'size takes pixels.
;;   (set-fonts! 'text '("Libertinus Serif") 'code '("Cascadia Code") 'size 18)
;; Families left out stay as they were; zoom changes only the size.
(define *fonts* (list '(default) '(default) '(default) 16))
(define *base-font-size* 16)

(define (send-fonts!)
  (%request (cons 'fonts *fonts*)))

(define (set-fonts! . options)
  (define (get key default) (let ((p (memq key options))) (if p (cadr p) default)))
  (define (families key old) (let ((v (get key old))) (if (eq? v 'default) '(default) v)))
  (let ((size (get 'size #f)))
    (when size (set! *base-font-size* size))
    (set! *fonts* (list (families 'text (car *fonts*))
                        (families 'code (cadr *fonts*))
                        (families 'ui (caddr *fonts*))
                        (or size (cadddr *fonts*))))
    (send-fonts!)))

(define (font-size) (cadddr *fonts*))

(define (set-font-size! n)
  (let ((n (max 6 (min 72 n))))
    (set! *fonts* (list (car *fonts*) (cadr *fonts*) (caddr *fonts*) n))
    (send-fonts!)
    (message "Font size ~a" n)))

;; Font pickers: each family shows as you move, Escape goes back.
(define (choose-font! which label)
  (let* ((saved *fonts*)
         (index (case which ((text) 0) ((code) 1) (else 2)))
         (current (list-ref (%query '(fonts)) index))
         (families (%query '(font-families)))
         (r (pick label 'mode 'orderless
                  'items (map (lambda (f) (candidate f f (if (string=? f current) "current" "")))
                              families)
                  'initial (let loop ((l families) (i 0))
                             (cond ((null? l) 0)
                                   ((string=? (car l) current) i)
                                   (else (loop (cdr l) (+ i 1)))))
                  'preview (lambda (f) (set-fonts! which (list f)))
                  'live #t)))
    (if r
        (begin (set-fonts! which (list r))
               (message "~a font: ~a. To keep it, put (set-fonts! '~a '(~s)) in init.scm"
                        label r which r))
        (begin (set! *fonts* saved) (send-fonts!)))))

(define-command (choose-text-font)
  "Pick the font for text from the installed families."
  (choose-font! 'text "Text"))

(define-command (choose-code-font)
  "Pick the font for code (code blocks, inline code) from the installed families."
  (choose-font! 'code "Code"))

(define-command (choose-ui-font)
  "Pick the font for pickers, dialogs and the status line."
  (choose-font! 'ui "Interface"))

(define-command (zoom-in)
  "Make the text larger."
  (set-font-size! (+ (font-size) (max 1 (round (/ (font-size) 10))))))

(define-command (zoom-out)
  "Make the text smaller."
  (set-font-size! (- (font-size) (max 1 (round (/ (font-size) 10))))))

(define-command (zoom-reset)
  "Back to the font size the flavour or set-fonts! chose."
  (set-font-size! *base-font-size*))

(define-command (toggle-auto-fill)
  "Turn hard wrap while typing on or off for Markdown, Org and text files."
  (set-option! 'auto-fill (if (null? (option 'auto-fill)) '("md" "markdown" "org" "txt") '()))
  (message "Auto-fill: ~a" (if (null? (option 'auto-fill)) "off" "on")))

(define-command (toggle-measure)
  "Switch between a centred column of 80 characters and the full width."
  (set-option! 'measure (if (option 'measure) #f 80))
  (message "Measure: ~a" (or (option 'measure) "full width")))
