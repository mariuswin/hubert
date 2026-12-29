;;; search.scm: the searches of the Emacs setup (vertico, orderless,
;;; consult, consult-dir, zoxide, fzf). Matching, directory walks, content
;;; search and zoxide run in Rust; these commands only say what to search
;;; and what to do with the result.

(define-command (recent-files)
  "Pick a recently opened file (fzf matching), like recentf."
  (let ((r (pick "Recent file" 'mode 'fuzzy 'scheme 'path
                 'sources '((recent-files)))))
    (when r (visit r))))

(define-command (find-folder)
  "Pick a folder: your projects (the project kind) first, then zoxide's,
then the folders of recent files, then every other folder under ~ (fzf
matching), like consult-dir."
  (let ((r (pick "Folder" 'mode 'fuzzy 'scheme 'path 'dedupe #t
                 'groups '("Projects" "zoxide" "Recent files' folders" "Other folders")
                 'sources (list (list 'dirs (project-paths) 0) '(zoxide 1) '(recent-dirs 2)
                                (list 'walk (home-directory) 'dirs 500000 3)))))
    (when r (visit r))))

(define-command (zoxide-jump)
  "Pick a folder from zoxide, then every other folder under ~."
  (let ((r (pick "zoxide" 'mode 'orderless 'scheme 'path 'dedupe #t
                 'groups '("zoxide" "Other folders")
                 'sources (list '(zoxide 0) (list 'walk (home-directory) 'dirs 500000 1)))))
    (when r (visit r))))

(define-command (find-file)
  "Pick a file below the current folder, like fd."
  (let* ((root (current-directory*))
         (r (pick (string-append "File in " (abbreviate root))
                  'mode 'orderless 'scheme 'path
                  'sources (list (list 'walk root 'files 50000)))))
    (when r (visit r))))

(define-command (search-project)
  "Search the contents of the project's files, like ripgrep. With a leading
punctuation character, #term#filter searches for term and filters the hits."
  (let* ((root (project-root (current-directory*)))
         (r (pick (string-append "Search " (abbreviate root))
                  'mode 'orderless 'sources (list (list 'grep root)))))
    (when r (visit r))))

(define-command (search-project-literal)
  "Search the project's files for the typed text exactly, spaces and
punctuation included, like rg -F. #term#filter works as in search-project."
  (let* ((root (project-root (current-directory*)))
         (r (pick (string-append "Search literally " (abbreviate root))
                  'mode 'orderless 'sources (list (list 'grep root 'literal)))))
    (when r (visit r))))

(define-command (search-lines)
  "Search the lines of this buffer; the cursor follows the selection and
Escape goes back, like consult-line."
  (let ((r (pick "Line" 'mode 'orderless 'sources '((buffer-lines)) 'live #t)))
    (when r (visit r))))

(define-command (switch-buffer)
  "Pick an open buffer."
  (let ((r (pick "Buffer" 'mode 'orderless 'sources '((buffers)))))
    (when r (visit r))))

(define-command (command-palette)
  "Pick any command by name and run it."
  (let ((r (pick "Command" 'mode 'orderless
                 'items (map (lambda (c)
                               (candidate (symbol->string (command-name c))
                                          (command-name c)
                                          (let ((key (shortest-key (command-name c))))
                                            (if key
                                                (string-append (first-line (command-doc c)) "   " key)
                                                (first-line (command-doc c))))))
                             (filter (lambda (c) (not (memq (command-name c) hidden-from-palette)))
                                     (all-commands))))))
    (when r (run-command r))))

;; Commands that only make sense on a key in a particular place.
(define hidden-from-palette
  '(move-left move-right move-up move-down select-left select-right select-up
    select-down picker-next picker-previous picker-page-down picker-page-up
    picker-accept picker-cancel picker-toggle-fuzzy picker-preview))

(bind-all! global-map
  "Ctrl+KeyP" 'recent-files
  "Ctrl+Shift+KeyO" 'find-folder
  "Ctrl+KeyO" 'find-file
  "Ctrl+Shift+KeyF" 'search-project
  "Ctrl+Alt+KeyF" 'search-project-literal
  "Ctrl+KeyF" 'search-lines
  "Alt+KeyO KeyB" 'switch-buffer
  "Ctrl+Shift+KeyP" 'command-palette
  ;; The Emacs M-m leader for files.
  "Alt+KeyM KeyF KeyR" 'recent-files
  "Alt+KeyM KeyF KeyF" 'open-dialog
  "Alt+KeyM KeyF KeyG" 'search-project
  "Alt+KeyM KeyF KeyS" 'search-project-literal
  "Alt+KeyM KeyF KeyL" 'search-lines
  "Alt+KeyM KeyF KeyD" 'find-folder
  "Alt+KeyM KeyF KeyZ" 'zoxide-jump)
