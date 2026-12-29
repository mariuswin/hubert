;;; files.scm: the file browser (dired), in Scheme.
;;;
;;; Rust shows the listing: it reads folders on a background thread, draws
;;; the entries and marks, moves the cursor, and does type-to-select
;;; (letters and digits jump to the best match). Everything a key does is
;;; here, written over these primitives:
;;;
;;;   (dired-state)            the browser's state, an alist (see below)
;;;   (dired-entries)          every listed entry: ((path kind) ...)
;;;   (dired-do op args ...)   change the view: reload, hidden, details,
;;;                            expand, mark, move, goto, rename-start,
;;;                            rename-end, typeahead-push/-pop/-clear
;;;   copy-files move-files trash-files delete-files rename-files
;;;   create-path              file jobs on a background thread (core.scm)
;;;
;;; The history, the file clipboard and the dialogs live here too.

;;; ----- the browser's state ------------------------------------------------

(define (dired-state)
  "The file browser's state, or #f if there is none: an alist with dir,
current (the path at the cursor or #f), current-kind (dir file executable
symlink symlink-dir), current-expanded, marked (paths), count, hidden,
details, renaming, typeahead (a type-to-select query is running)."
  (%query '(dired-state)))

(define (state-ref s key) (let ((p (assq key s))) (and p (cadr p))))

(define (dired-entries) (%query '(dired-entries)))

(define (dired-do . args) (%request (cons 'dired args)))

(define (dir-kind? kind) (memq kind '(dir symlink-dir)))

;; The marked entries, or the one at the cursor.
(define (targets s)
  (let ((marked (state-ref s 'marked)))
    (cond ((pair? marked) marked)
          ((state-ref s 'current) => list)
          (else '()))))

(define (name-of path) (path-last path))

(define (describe paths)
  (if (= (length paths) 1) (name-of (car paths)) (format "~a items" (length paths))))

;; Runs BODY with S bound to the state, if a file browser is open.
(define-syntax with-dired
  (syntax-rules ()
    ((_ (s) body ...)
     (let ((s (dired-state)))
       (if s (begin body ...) (message "No file browser"))))))

;;; ----- history ------------------------------------------------------------

;; Every folder shown is recorded (the dired-visit hook); going back and
;; forward moves in the list without recording.
(define *dired-history* '())            ; oldest first
(define *dired-history-pos* 0)

(define (record-visit! dir)
  (let ((n (length *dired-history*)))
    (unless (and (< *dired-history-pos* n)
                 (string=? dir (list-ref *dired-history* *dired-history-pos*)))
      (set! *dired-history*
            (append (list-head *dired-history* (min n (+ *dired-history-pos* 1))) (list dir)))
      (set! *dired-history-pos* (- (length *dired-history*) 1)))))

(add-hook! 'dired-visit record-visit!)

;; zoxide learns every folder you browse.
(define (zoxide-add dir) (%request (list 'zoxide-add dir)))
(add-hook! 'dired-visit zoxide-add)

(define (history-go delta)
  (with-dired (s)
    (let ((i (+ *dired-history-pos* delta)))
      (if (and (>= i 0) (< i (length *dired-history*)))
          (begin
            (set! *dired-history-pos* i)
            (open-folder (list-ref *dired-history* i) (state-ref s 'dir)))
          (message (if (< delta 0) "No earlier folder" "No later folder"))))))

(define-command (dired-history-back)
  "Go back to the previously shown folder."
  (history-go -1))

(define-command (dired-history-forward)
  "Go forward in the folder history."
  (history-go 1))

;;; ----- moving around ------------------------------------------------------

(define-command (dired-open)
  "Open the file or folder at the cursor."
  (with-dired (s)
    (let ((p (state-ref s 'current)))
      (when p
        (if (dir-kind? (state-ref s 'current-kind))
            (open-folder p)
            (open-file p))))))

(define-command (dired-open-external)
  "Open the entry at the cursor with the system app (xdg-open)."
  (with-dired (s)
    (let ((p (state-ref s 'current)))
      (when p (run-detached "xdg-open" p)))))

(define-command (dired-up)
  "Go to the parent folder, with the cursor on the folder you left."
  (with-dired (s)
    (let ((dir (state-ref s 'dir)))
      (unless (string=? dir "/")
        (open-folder (path-parent dir) dir)))))

(define-command (dired-backspace)
  "Shorten the type-to-select query, or go up when there is none."
  (with-dired (s)
    (if (state-ref s 'typeahead) (dired-do 'typeahead-pop) (dired-up))))

(define-command (dired-dot)
  "Extend a running type-to-select query with a dot, else toggle dotfiles."
  (with-dired (s)
    (if (state-ref s 'typeahead) (dired-do 'typeahead-push ".") (dired-toggle-hidden))))

(define-command (dired-space)
  "Extend a running type-to-select query with a space, else go down."
  (with-dired (s)
    (if (state-ref s 'typeahead) (dired-do 'typeahead-push " ") (dired-do 'move 1))))

(define-command (dired-escape)
  "Clear the type-to-select query, else unmark everything."
  (with-dired (s)
    (cond ((state-ref s 'typeahead) (dired-do 'typeahead-clear))
          ((pair? (state-ref s 'marked)) (dired-do 'mark #t #f)))))

(define-command (dired-refresh)
  "Read the folder again."
  (dired-do 'reload))

(define-command (dired-jump)
  "Show the current file's folder in the file browser, cursor on the file."
  (let ((file (current-file)))
    (if file
        (open-folder (current-directory*) file)
        (open-folder (current-directory*)))))

;;; ----- what is shown ------------------------------------------------------

(define-command (dired-toggle-hidden)
  "Show or hide dotfiles."
  (with-dired (s)
    (let ((on (not (state-ref s 'hidden))))
      (dired-do 'hidden on)
      (message (if on "Showing dotfiles" "Hiding dotfiles")))))

(define-command (dired-toggle-details)
  "Show or hide sizes and dates."
  (with-dired (s) (dired-do 'details (not (state-ref s 'details)))))

(define-command (dired-toggle-subtree)
  "Expand or collapse the folder at the cursor in place."
  (with-dired (s)
    (when (dir-kind? (state-ref s 'current-kind))
      (dired-do 'expand (state-ref s 'current) (not (state-ref s 'current-expanded))))))

;;; ----- marks --------------------------------------------------------------

(define (mark-and-move delta)
  (with-dired (s)
    (let ((p (state-ref s 'current)))
      (when p
        (dired-do 'mark (list p) #t)
        (dired-do 'move delta)))))

(define-command (dired-mark-down)
  "Mark the entry and move down."
  (mark-and-move 1))

(define-command (dired-mark-up)
  "Mark the entry and move up."
  (mark-and-move -1))

(define-command (dired-toggle-mark)
  "Mark or unmark the entry at the cursor."
  (with-dired (s)
    (let ((p (state-ref s 'current)))
      (when p (dired-do 'mark (list p) (not (member p (state-ref s 'marked))))))))

(define-command (dired-toggle-all-marks)
  "Swap marks: marked entries become unmarked and the others marked."
  (with-dired (s)
    (let* ((marked (state-ref s 'marked))
           (others (filter (lambda (p) (not (member p marked))) (map car (dired-entries)))))
      (dired-do 'mark marked #f)
      (dired-do 'mark others #t))))

(define-command (dired-unmark-all)
  "Unmark every entry."
  (dired-do 'mark #t #f))

(define (string-contains? s part)
  (let ((n (string-length s)) (m (string-length part)))
    (let loop ((i 0))
      (cond ((> (+ i m) n) #f)
            ((string=? (substring s i (+ i m)) part) #t)
            (else (loop (+ i 1)))))))

(define-command (dired-mark-matching)
  "Mark the entries whose name contains a text (case-insensitive)."
  (with-dired (s)
    (let ((part (read-string "Mark names containing")))
      (when (and part (not (string=? part "")))
        (let* ((want (string-downcase part))
               (hits (filter (lambda (p) (string-contains? (string-downcase (name-of p)) want))
                             (map car (dired-entries)))))
          (dired-do 'mark hits #t)
          (message "Marked ~a item(s)" (length hits)))))))

;;; ----- the file clipboard -------------------------------------------------

;; Ctrl+C / Ctrl+X put paths here; Ctrl+V copies or moves them into the
;; folder shown.
(define *file-clipboard* '())
(define *file-clipboard-cut* #f)

(define (key-hint command)
  (let ((k (shortest-key command))) (if k (string-append " — paste with " k) "")))

(define-command (dired-copy)
  "Copy the marked entries (or the one at the cursor) to the file clipboard."
  (with-dired (s)
    (let ((paths (targets s)))
      (set! *file-clipboard* paths)
      (set! *file-clipboard-cut* #f)
      (message "Copied ~a~a" (describe paths) (key-hint 'dired-paste)))))

(define-command (dired-cut)
  "Cut the marked entries (or the one at the cursor) to the file clipboard."
  (with-dired (s)
    (let ((paths (targets s)))
      (set! *file-clipboard* paths)
      (set! *file-clipboard-cut* #t)
      (message "Cut ~a~a to move" (describe paths) (key-hint 'dired-paste)))))

(define-command (dired-paste)
  "Paste the file clipboard into the folder shown."
  (with-dired (s)
    (if (null? *file-clipboard*)
        (message "The file clipboard is empty")
        (let* ((cut *file-clipboard-cut*)
               (paths *file-clipboard*)
               (r (if cut (move-files paths (state-ref s 'dir)) (copy-files paths (state-ref s 'dir)))))
          (when cut (set! *file-clipboard* '()))
          (report-job (if cut "Moved" "Copied") r)
          (dired-do 'reload (and (pair? (job-paths r)) (car (job-paths r))))))))

(define (transfer-to verb job)
  (with-dired (s)
    (let ((paths (targets s)))
      (when (pair? paths)
        (let ((r (pick (format "~a ~a to" verb (describe paths)) 'mode 'fuzzy 'scheme 'path 'dedupe #t
                       'groups '("zoxide" "Recent files' folders")
                       'sources '((zoxide 0) (recent-dirs 1)))))
          (when (and r (eq? (car r) 'dir))
            (let ((result (job paths (cadr r))))
              (report-job (if (eq? job copy-files) "Copied" "Moved") result)
              (dired-do 'mark paths #f)
              (dired-do 'reload))))))))

(define-command (dired-copy-to)
  "Copy the marked entries (or the one at the cursor) to a folder you pick."
  (transfer-to "Copy" copy-files))

(define-command (dired-move-to)
  "Move the marked entries (or the one at the cursor) to a folder you pick."
  (transfer-to "Move" move-files))

;;; ----- trash, delete, create ----------------------------------------------

(define (remove-entries permanent)
  (with-dired (s)
    (let ((paths (targets s)))
      (when (and (pair? paths)
                 (if permanent
                     (confirm (format "Delete ~a permanently?" (describe paths)) #f "Delete")
                     (confirm (format "Move ~a to the trash?" (describe paths)) #f "Trash")))
        (let ((r (if permanent (delete-files paths) (trash-files paths))))
          (report-job (if permanent "Deleted" "Trashed") r)
          (dired-do 'reload))))))

(define-command (dired-trash)
  "Move the marked entries (or the one at the cursor) to the trash."
  (remove-entries #f))

(define-command (dired-delete)
  "Delete the marked entries (or the one at the cursor) permanently."
  (remove-entries #t))

;; The entry of DIR that PATH is in: "/d/a/b/c" in "/d" -> "/d/a".
(define (top-entry dir path)
  (let* ((base (if (string=? dir "/") "/" (string-append dir "/")))
         (n (string-length base)))
    (if (and (> (string-length path) n) (string=? base (substring path 0 n)))
        (let loop ((i n))
          (cond ((= i (string-length path)) path)
                ((char=? (string-ref path i) #\/) (substring path 0 i))
                (else (loop (+ i 1)))))
        path)))

(define-command (dired-create)
  "Create a file, or a folder if the name ends with /."
  (with-dired (s)
    (let* ((dir (state-ref s 'dir))
           (name (read-string (string-append "New in " (abbreviate dir) " (end with / for a folder)"))))
      (when (and name (not (string=? name "")))
        (let ((r (create-path dir name)))
          (if (null? (job-errors r))
              (let ((p (car (job-paths r))))
                (message "Created ~a" (abbreviate p))
                (dired-do 'reload (top-entry dir p)))
              (message "Cannot create ~a: ~a" name (car (job-errors r)))))))))

(define-command (dired-copy-path)
  "Copy the paths of the marked entries (or the one at the cursor)."
  (with-dired (s)
    (let ((paths (targets s)))
      (when (pair? paths)
        (let ((text (join-strings paths " ")))
          (set-clipboard! text)
          (message "Copied ~a" text))))))

;;; ----- rename (wdired) ----------------------------------------------------

(define-command (dired-rename)
  "Rename by editing the names as text; dired-rename-apply applies."
  (with-dired (s)
    (when (> (state-ref s 'count) 0)
      (dired-do 'rename-start)
      (message "Rename: edit the names, ~a applies, ~a aborts"
               (or (shortest-key 'dired-rename-apply) "dired-rename-apply")
               (or (shortest-key 'dired-rename-abort) "dired-rename-abort")))))

(define-command (dired-rename-abort)
  "Drop the edited names."
  (dired-do 'rename-end)
  (message "Rename aborted"))

(define-command (dired-rename-apply)
  "Rename the entries whose names you edited."
  (let ((plan (%query '(dired-rename-plan))))
    (cond ((not plan) (message "No file browser"))
          ((and (pair? plan) (eq? (car plan) 'error))
           (message "Cannot rename: ~a" (cadr plan)))
          (else
           (dired-do 'rename-end)
           (if (null? plan)
               (message "Nothing renamed")
               (let ((r (rename-files plan)))
                 (report-job "Renamed" r)
                 (dired-do 'reload (and (pair? (job-paths r)) (car (job-paths r))))))))))

;;; ----- keys ---------------------------------------------------------------

(define-keymap dired-map)
(bind-all! dired-map
  "Enter" 'dired-open                 "ArrowRight" 'dired-open
  "Shift+Enter" 'dired-open-external
  "ArrowLeft" 'dired-up               "Alt+ArrowUp" 'dired-up
  "Backspace" 'dired-backspace
  "Alt+ArrowLeft" 'dired-history-back "Alt+ArrowRight" 'dired-history-forward
  "." 'dired-dot
  "(" 'dired-toggle-details
  "Tab" 'dired-toggle-subtree
  "Ctrl+Shift+ArrowDown" 'dired-mark-down
  "Ctrl+Shift+ArrowUp" 'dired-mark-up
  "Ctrl+Space" 'dired-toggle-mark
  "Ctrl+KeyA" 'dired-toggle-all-marks
  "Escape" 'dired-escape
  "Space" 'dired-space
  "Ctrl+KeyC" 'dired-copy
  "Ctrl+KeyX" 'dired-cut
  "Ctrl+KeyV" 'dired-paste
  "Delete" 'dired-trash
  "Shift+Delete" 'dired-delete
  "F2" 'dired-rename
  "F5" 'dired-refresh
  "Alt+Shift+KeyC" 'dired-copy-path
  "Ctrl+Shift+KeyN" 'dired-create
  "Ctrl+KeyR" 'zoxide-jump)

(define-keymap dired-rename-map)
(bind-all! dired-rename-map
  "Ctrl+KeyS" 'dired-rename-apply
  "Ctrl+Enter" 'dired-rename-apply
  "Escape" 'dired-rename-abort)

(bind! global-map "Alt+KeyO Alt+KeyJ" 'dired-jump)

(set-keymap-stack! 'dired '(dired-map cua-map global-map))
(set-keymap-stack! 'dired-rename '(dired-rename-map cua-map global-map))

(define-command (recover-files)
  "Show the copies of unsaved text an earlier Hubert left after a crash
($XDG_STATE_HOME/hubert/recover). Each is named after its file, slashes as
!; open one to take its text back, delete it when done."
  (open-folder (string-append (or (getenv "XDG_STATE_HOME")
                                  (string-append (getenv "HOME") "/.local/state"))
                              "/hubert/recover")))
