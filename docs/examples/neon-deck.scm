;;; Neon Deck: an example, not a part of Hubert.
;;;
;;; A deliberately loud look that shows how much of the editor an init.scm
;;; can change. Nobody maintains it. To try it:
;;;
;;;   cp docs/examples/neon-deck.scm ~/.config/hubert/init.scm

;; A palette: a dozen colours make the editor, the pickers and the syntax.
(define-palette-theme neon "Synthwave, far past bedtime." 'dark
  '((bg . "#12061f") (bg-alt . "#ff2e97") (border . "#00f0ff")
    (fg . "#f4e9ff") (dim . "#8a63c7") (accent . "#fff200")
    (red . "#ff2e97") (orange . "#ff8b2b") (yellow . "#fff200")
    (green . "#39ff88") (blue . "#00f0ff") (magenta . "#c77dff")
    (cyan . "#39ff88"))
  'faces
  '((keyword "#ff2e97" bold)
    (function "#12061f" bold (bg "#00f0ff"))      ; names as neon signs
    (type "#fff200" bold italic)
    (comment "#b48cf2" italic (scale 1.12))
    (constant.numeric "#ff8b2b" bold (scale 1.3)) ; numbers shout
    (string "#39ff88" (bg "#0d2b26"))))

;; Black on hot pink for the bar, and segments of your own in it.
(define-theme neon-deck "Neon, with a hot pink status bar." 'dark
  'inherit 'neon
  'colors '((status-text "#12061f") (status-border "#fff200")
            (panel "#1f0b36") (selection "#ff2e9766")))

(define-status-segment (flux)
  (let ((n (modulo (tm:sec (localtime (current-time))) 9)))
    (string-append "FLUX " (make-string (+ n 1) #\▮) (make-string (- 8 n) #\▯))))

(define-flavour (neon-deck)
  "Insert coin."
  (set-fonts! 'text '("Cascadia Code") 'code '("Cascadia Code")
              'ui '("Cascadia Code") 'size 14)
  (set-option! 'dark-theme 'neon-deck)
  (set-option! 'theme 'neon-deck)
  (set-status-line! 'text '("▚▚▚" modified name "▞▞▞" message)
                          '(flux "◢◤" position "◢◤" language) "  "))

(set-option! 'flavour 'neon-deck)
