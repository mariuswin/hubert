;;; images.scm: the image viewer, in Scheme.
;;;
;;; Rust shows one picture (app/src/viewer.rs): it decodes in the
;;; background, keeps the pictures next to it ready, and zooms and moves
;;; with the mouse. Everything a key does is here:
;;;
;;;   (image-state)            the picture shown, an alist: path, index and
;;;                            count (its place in the folder), width,
;;;                            height, zoom (percent), fitted; #f elsewhere
;;;   (image-do op args ...)   step N, zoom-by FACTOR, zoom SCALE|#f (fit),
;;;                            toggle-zoom, pan RIGHT DOWN (parts of the
;;;                            window), refresh, leave
;;;
;;; The file commands are the file browser's (files.scm), for one file.

(define (image-state) (%query '(image-state)))
(define (image-do . args) (%request (cons 'image args)))

;; Runs BODY with P bound to the path of the picture shown.
(define-syntax with-image
  (syntax-rules ()
    ((_ (p) body ...)
     (let ((s (image-state)))
       (if s
           (let ((p (state-ref s 'path))) body ...)
           (message "No picture"))))))

(define-option image-zoom-step 1.25
  "How much larger one press of + makes a picture.")

;;; ----- through the folder -------------------------------------------------

(define-command (image-next)
  "Show the next picture of the folder, in the file browser's order."
  (image-do 'step 1))

(define-command (image-previous)
  "Show the previous picture of the folder."
  (image-do 'step -1))

(define-command (image-first)
  "Show the first picture of the folder."
  (image-do 'step -1000000000))

(define-command (image-last)
  "Show the last picture of the folder."
  (image-do 'step 1000000000))

(define-command (image-leave)
  "Close the viewer and go to the picture in the file browser."
  (image-do 'leave))

;;; ----- size and place -----------------------------------------------------

(define-command (image-zoom-in)
  "Show the picture larger."
  (image-do 'zoom-by (exact->inexact (option 'image-zoom-step))))

(define-command (image-zoom-out)
  "Show the picture smaller."
  (image-do 'zoom-by (/ 1.0 (option 'image-zoom-step))))

(define-command (image-fit)
  "Show all of the picture, as large as the window lets it."
  (image-do 'zoom #f))

(define-command (image-actual-size)
  "Show one pixel of the picture on one of the screen."
  (image-do 'zoom 1.0))

(define-command (image-toggle-zoom)
  "Turn between all of the picture and its actual size."
  (image-do 'toggle-zoom))

(define-command (image-pan-left) "Move to the left in the picture." (image-do 'pan -0.25 0.0))
(define-command (image-pan-right) "Move to the right in the picture." (image-do 'pan 0.25 0.0))
(define-command (image-pan-up) "Move up in the picture." (image-do 'pan 0.0 -0.25))
(define-command (image-pan-down) "Move down in the picture." (image-do 'pan 0.0 0.25))

;;; ----- the file -----------------------------------------------------------

(define (image-changed!)
  ;; The folder is another one now: for the browser and for the viewer.
  (when (dired-state) (dired-do 'reload))
  (image-do 'refresh))

(define-command (image-trash)
  "Move the picture to the trash and show the next one."
  (with-image (p)
    (when (confirm (format "Move ~a to the trash?" (name-of p)) #f "Trash")
      (report-job "Trashed" (trash-files (list p)))
      (image-changed!))))

(define-command (image-delete)
  "Delete the picture permanently and show the next one."
  (with-image (p)
    (when (confirm (format "Delete ~a permanently?" (name-of p)) #f "Delete")
      (report-job "Deleted" (delete-files (list p)))
      (image-changed!))))

(define-command (image-rename)
  "Give the picture another name; with a / it moves to that folder."
  (with-image (p)
    (let ((name (read-string "New name" (name-of p))))
      (when (and name (not (member name (list "" (name-of p)))))
        (let ((r (rename-files (list (list p (string-append (path-parent p) "/" name))))))
          (report-job "Renamed" r)
          (when (dired-state) (dired-do 'reload))
          (if (pair? (job-paths r))
              (open-file (car (job-paths r)))
              (image-do 'refresh)))))))

(define-command (image-copy)
  "Copy the picture's file; paste it in the file browser."
  (with-image (p) (file-clipboard! (list p) #f)))

(define-command (image-cut)
  "Cut the picture's file; paste it in the file browser to move it."
  (with-image (p) (file-clipboard! (list p) #t)))

(define-command (image-copy-path)
  "Copy the picture's path."
  (with-image (p)
    (set-clipboard! p)
    (message "Copied ~a" p)))

(define-command (image-open-external)
  "Open the picture with the system app (xdg-open)."
  (with-image (p) (run-detached "xdg-open" p)))

(define-command (image-as-text)
  "Open the picture's file as text: the source of an SVG."
  (with-image (p)
    (if (string-suffix-ci? ".svg" p)
        (%request (list 'open-text p))
        (message "Only an SVG is text"))))

;;; ----- keys ---------------------------------------------------------------

(define-keymap image-map)
(bind-all! image-map
  "ArrowRight" 'image-next            "ArrowLeft" 'image-previous
  "ArrowDown" 'image-next             "ArrowUp" 'image-previous
  "Space" 'image-next                 "Shift+Space" 'image-previous
  "PageDown" 'image-next              "PageUp" 'image-previous
  "Home" 'image-first                 "End" 'image-last
  "+" 'image-zoom-in                  "-" 'image-zoom-out
  "0" 'image-fit                      "1" 'image-actual-size
  "Enter" 'image-toggle-zoom
  "Shift+ArrowLeft" 'image-pan-left   "Shift+ArrowRight" 'image-pan-right
  "Shift+ArrowUp" 'image-pan-up       "Shift+ArrowDown" 'image-pan-down
  "Escape" 'image-leave               "Backspace" 'image-leave
  "Alt+ArrowUp" 'image-leave
  "Ctrl+KeyC" 'image-copy             "Ctrl+KeyX" 'image-cut
  "Alt+Shift+KeyC" 'image-copy-path
  "Delete" 'image-trash               "Shift+Delete" 'image-delete
  "F2" 'image-rename
  "Shift+Enter" 'image-open-external
  "Ctrl+KeyU" 'image-as-text)

(set-keymap-stack! 'image '(image-map cua-map global-map))
