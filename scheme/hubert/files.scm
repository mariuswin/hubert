;;; files.scm: the file browser (dired) keys and commands.
;;;
;;; The listing, marks and file operations are built-ins in Rust; this file
;;; says which key does what, and adds the commands written in Scheme.

(define-builtin dired-open "Open the file or folder under the cursor.")
(define-builtin dired-open-external "Open the entry under the cursor with the system app.")
(define-builtin dired-up "Go to the parent folder, with the cursor on the folder you left.")
(define-builtin dired-backspace "Shorten the type-to-select query, or go up when there is none.")
(define-builtin dired-history-back "Go back to the previously visited folder.")
(define-builtin dired-history-forward "Go forward in the folder history.")
(define-builtin dired-parent "Go to the parent folder.")
(define-builtin dired-toggle-hidden "Show or hide dotfiles.")
(define-builtin dired-dot "Extend a running type-to-select query with a dot, else toggle dotfiles.")
(define-builtin dired-space "Extend a running type-to-select query with a space.")
(define-builtin dired-toggle-details "Show or hide sizes and dates.")
(define-builtin dired-toggle-subtree "Expand or collapse the folder under the cursor in place.")
(define-builtin dired-mark-down "Mark the entry and move down.")
(define-builtin dired-mark-up "Mark the entry and move up.")
(define-builtin dired-toggle-mark "Mark or unmark the entry under the cursor.")
(define-builtin dired-toggle-all-marks "Mark every entry, or unmark them all.")
(define-builtin dired-escape "Clear the type-to-select query, else unmark everything.")
(define-builtin dired-copy "Copy the marked entries (or the one under the cursor) to the file clipboard.")
(define-builtin dired-cut "Cut the marked entries (or the one under the cursor) to the file clipboard.")
(define-builtin dired-paste "Paste the file clipboard into this folder.")
(define-builtin dired-trash "Move the marked entries (or the one under the cursor) to the trash.")
(define-builtin dired-delete "Delete the marked entries (or the one under the cursor) permanently.")
(define-builtin dired-rename "Rename by editing the names as text.")
(define-builtin dired-rename-apply "Apply the edited names.")
(define-builtin dired-rename-abort "Drop the edited names.")
(define-builtin dired-refresh "Read the folder again.")
(define-builtin dired-copy-path "Copy the path of the entry under the cursor.")

(define (dired-create-named name)
  "Create NAME in the browsed folder: a folder if it ends with /."
  (%request (list 'dired-create name)))

(define-command (dired-create)
  "Create a file, or a folder if the name ends with /."
  (let ((dir (dired-directory)))
    (when dir
      (let ((name (read-string (string-append "New in " (abbreviate dir) " (end with / for a folder)"))))
        (when (and name (not (string=? name "")))
          (dired-create-named name))))))

(define-command (dired-jump)
  "Show the current file's folder in the file browser, cursor on the file."
  (let ((file (current-file)))
    (if file
        (open-folder (current-directory*) file)
        (open-folder (current-directory*)))))

(define-keymap dired-map)
(bind-all! dired-map
  "Enter" 'dired-open                 "ArrowRight" 'dired-open
  "Shift+Enter" 'dired-open-external
  "ArrowLeft" 'dired-up
  "Backspace" 'dired-backspace
  "Alt+ArrowLeft" 'dired-history-back "Alt+ArrowRight" 'dired-history-forward
  "Alt+ArrowUp" 'dired-parent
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
