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
                     (and s (not (string=? s "")) (read (open-string-input-port s)))))))
        (when v
          (set-option! (opt-name o) v)
          (message "~a = ~s" (opt-name o) v))))))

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
  '(position cursors lines language line-ending wrap encoding))

(set-status-line! 'dired
  '(path message)
  '(marked mode-name))
