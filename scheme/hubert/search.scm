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
  "Pick any command by name or by what it does, and run it. Commands of a
page (bound only in its own keymap) show on that page only."
  (let* ((ctx (or (editor-context) (quote ())))
         (here (append (if (assq 'folder ctx) '(dired-map dired-rename-map) '())
                       (let ((name (assq 'name ctx)))
                         (if name
                             (let ((km (assoc (cadr name) *buffer-keymaps*)))
                               (if km (list (cdr km)) '()))
                             '()))))
         (r (pick "Command" 'mode 'orderless
                  'items (map (lambda (c)
                                (let ((name (symbol->string (command-name c)))
                                      (key (shortest-key (command-name c))))
                                  (candidate (string-append name "  " (first-sentence (command-doc c)))
                                             (command-name c)
                                             (or key ""))))
                              (filter (lambda (c)
                                        (and (not (memq (command-name c) hidden-from-palette))
                                             (in-place? (command-name c) here)))
                                      (all-commands))))))
    (when r (run-command r))))

;; The keymaps active everywhere in a text buffer; every other keymap
;; belongs to one place (a page, the file browser, the picker).
(define everywhere-keymaps '(cua-map global-map))

(define (in-place? name here)
  "Whether command NAME belongs in the palette where HERE (the keymaps of
the current place) are active: it is bound nowhere, or in a keymap that is
active everywhere or in one of HERE."
  (let ((names (filter-map (lambda (km)
                             (and (exists (lambda (b) (eq? (cdr b) name)) (keymap-bindings (cdr km)))
                                  (car km)))
                           *keymaps*)))
    (or (null? names)
        (exists (lambda (n) (or (memq n here) (memq n everywhere-keymaps))) names))))

;; Commands that only make sense on a key in a particular place.
(define hidden-from-palette
  '(move-left move-right move-up move-down select-left select-right select-up
    select-down))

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
  "Alt+KeyM KeyF KeyD" 'find-folder)
