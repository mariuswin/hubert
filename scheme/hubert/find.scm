;;; find.scm: one search over your things (kinds.scm).
;;;
;;;   Alt+F       pick a note, bookmark, project or file of this one;
;;;               Alt+Enter lists what the typed text finds instead
;;;   *find*      a search as a page: a thing per line, to open, rename and
;;;               delete, several at once with several cursors

(define find-buffer "*find*")
(define find-query "")
(define find-rows '#())                 ; page line -> record or #f

(define (record-candidate r)
  (candidate (string-append (record-name r) "  " (record-detail r)) r
             (symbol->string (record-ref r 'kind)) 0))

(define-command (find-thing)
  "Pick one of your things by name, address or tag: notes, bookmarks and
projects (the option find-kinds), then the files of this project. Alt+Enter
takes the text as a search over their contents too and lists what it finds."
  (let ((r (pick "Find" 'mode 'orderless 'free #t 'preview-style 'off
                 'groups '("Your things" "Files here")
                 'items (map record-candidate (q (filter visible-kind (option 'find-kinds)) (sort-by 'changed >)))
                 'sources (list (list 'walk (project-root (current-directory*)) 'files 50000 1)))))
    (cond ((not r) #f)
          ((and (pair? r) (eq? (car r) 'input)) (find-show! (cadr r)))
          ((and (pair? r) (pair? (car r))) (act 'open r)) ; a record
          (else (visit r)))))

(define-command (find-things)
  "Search your things and list them on the *find* page: words match any
field or the text, then tag:guix, since:30d, before:2026-01-01, size:>1000,
!not, sort:-changed, limit:20. The first word may name the kinds: note,mark."
  (let ((text (read-string (format "Search (~a)" (string-join (map symbol->string (kinds)) ", ")) find-query)))
    (when text (find-show! text))))

(define (fit-text s n)
  ;; S in exactly N columns.
  (let ((len (string-length s)))
    (if (> len n) (string-append (substring s 0 (- n 1)) "…") (string-append s (make-string (- n len) #\space)))))

(define (day seconds)
  (if (and seconds (> seconds 0)) (strftime "%Y-%m-%d" (localtime seconds)) ""))

(define (find-render! line)
  (let* ((found (search find-query))
         (width (min 48 (fold-left max 4 (map (lambda (r) (string-length (record-name r))) found))))
         (head (list (format "~a: ~a   Enter open  F2 rename  Delete  f search  g again"
                             (if (string=? find-query "") "Everything" find-query) (length found))
                     ""))
         (rows (map (lambda (r)
                      (string-trim-right
                       (string-append (fit-text (record-name r) width) "  "
                                      (fit-text (day (changed r)) 10) "  "
                                      (fit-text (symbol->string (record-ref r 'kind)) 8)
                                      (record-detail r))))
                    found))
         (all (append head (if (null? rows) '("(nothing)") rows)))
         (here (max 0 (min line (- (length all) 1)))))
    (set! find-rows (list->vector (append '(#f #f) found)))
    (output-buffer find-buffer)
    (output-columns find-buffer)
    (output-clear find-buffer)
    (output-append find-buffer (string-join all "\n"))
    (output-buffer find-buffer #t)
    (goto-char (fold-left (lambda (pos l) (+ pos 1 (string-length l))) 0 (list-head all here)))))

(define (find-show! text)
  "List what the search TEXT finds on the *find* page."
  (set! find-query (string-trim-both text))
  (find-render! 2))

(define (find-line) (let ((c (assq 'cursor (or (editor-context) '())))) (if c (cadr c) 0)))

(define (find-record line)
  (and (< -1 line (vector-length find-rows)) (vector-ref find-rows line)))

(define (find-chosen)
  "The records on the lines with a cursor or a selection."
  (let ((l (assq 'cursor-lines (or (editor-context) '()))))
    (filter-map (lambda (e) (find-record (car e))) (if l (cdr l) '()))))

(define-command (find-open)
  "Open what is on this line, or on every line with a cursor."
  (let ((rs (find-chosen)))
    (if (null? rs) (message "Nothing on this line") (for-each (lambda (r) (act 'open r)) rs))))

(define-command (find-rename)
  "Rename what is on this line: a note or file on disk, a bookmark's title."
  (let ((r (find-record (find-line))) (line (find-line)))
    (cond ((not r) (message "Nothing on this line"))
          ((not (kind-rename (kind-of r))) (message "A ~a has no name to change" (record-ref r 'kind)))
          (else
           (let* ((old (if (eq? (kind-rename (kind-of r)) rename-record-file)
                           (path-last (record-path r))
                           (record-name r)))
                  (new (read-string (format "Rename ~a to" old) old)))
             (when (and new (not (string=? (string-trim-both new) "")) (not (string=? new old)))
               (let ((done ((kind-rename (kind-of r)) r (string-trim-both new))))
                 (find-render! line)
                 (when (and (pair? done) (assq 'errors done)) (report-job "Renamed" done)))))))))

(define-command (find-delete)
  "Delete what is on this line, or on every line with a cursor: files go to
the trash."
  (let ((rs (find-chosen)) (line (find-line)))
    (cond ((null? rs) (message "Nothing on this line"))
          ((find (lambda (r) (not (kind-delete (kind-of r)))) rs)
           => (lambda (r) (message "A ~a cannot be deleted here" (record-ref r 'kind))))
          ((confirm (if (null? (cdr rs))
                        (format "Move ~a to the trash?" (record-name (car rs)))
                        (format "Move ~a things to the trash?" (length rs)))
                    #f "Delete")
           (for-each (lambda (r) (act 'delete r)) rs)
           (find-render! line)))))

(define-command (find-refresh)
  "Do the search of the *find* page again."
  (find-render! (find-line)))

(define-keymap find-page-map)
(bind-all! find-page-map
  "Enter" 'find-open
  "F2" 'find-rename
  "Delete" 'find-delete
  "KeyF" 'find-things
  "KeyG" 'find-refresh)
(set-buffer-keymap! find-buffer 'find-page-map)

(bind-all! global-map
  "Alt+KeyF" 'find-thing)
