;;; agenda.scm: the *agenda* page, like Org's agenda. It gathers the
;;; headings with a TODO keyword from the .org files under the
;;; agenda-folders (Schemer's tasks.org and inbox.org live in ~/chats):
;;; dated ones first (SCHEDULED or DEADLINE on the line below), then the
;;; rest by project. A page like *changes*: lines, a buffer keymap, and
;;; the files themselves, which it edits in place (open buffers follow).

(define agenda-buffer "*agenda*")
(define agenda-open-states '("TODO" "NEXT" "WAITING"))
(define agenda-places '#())             ; page line -> (path line) or #f

(define-option agenda-folders '("~/chats" "~/org" "~/notes")
  "Folders whose .org files the agenda reads (missing ones are skipped).")

(define-record-type task
  (fields path line state title date project))

(define (agenda-org-files)
  (apply append
         (map (lambda (dir)
                (let ((d (expand-home dir)))
                  (if (file-is-directory? d)
                      (let-values (((lines _) (sh-lines d "fd --type file --extension org --print0 . | tr '\\0' '\\n'" #t)))
                        (map (lambda (l) (string-append d "/" (if (string-prefix? "./" l) (substring l 2) l)))
                             lines))
                      '())))
              (option 'agenda-folders))))

(define (agenda-project path)
  ;; The folder a file is in, relative to its agenda folder: "Sync/Code/hubert".
  (let loop ((ds (option 'agenda-folders)))
    (if (null? ds)
        (abbreviate (path-parent path))
        (let ((d (expand-home (car ds))))
          (if (under? path d)
              (let ((rel (substring (path-parent path) (min (string-length (path-parent path))
                                                            (+ 1 (string-length d))))))
                (if (string=? rel "") (path-last d) rel))
              (loop (cdr ds)))))))

(define (file-lines path)
  (call-with-input-file path
    (lambda (port)
      (set-port-encoding! port "UTF-8")
      (let loop ((acc '()))
        (let ((l (read-line port)))
          (if (eof-object? l) (reverse acc) (loop (cons l acc))))))))

(define (org-date line)
  ;; "2026-12-30" from a SCHEDULED: or DEADLINE: line, else #f.
  (let ((m (string-match "(SCHEDULED|DEADLINE): *<([0-9]{4}-[0-9]{2}-[0-9]{2})" line)))
    (and m (match:substring m 2))))

(define (file-tasks path)
  (let ((project (agenda-project path)))
    (let loop ((ls (false-if-exception (file-lines path))) (n 0) (acc '()))
      (cond ((or (not ls) (null? ls)) (reverse acc))
            ((string-match "^\\*+ +(TODO|NEXT|WAITING) +(.*)$" (car ls))
             => (lambda (m)
                  (loop (cdr ls) (+ n 1)
                        (cons (make-task path n (match:substring m 1) (match:substring m 2)
                                         (and (pair? (cdr ls)) (org-date (cadr ls)))
                                         project)
                              acc))))
            (else (loop (cdr ls) (+ n 1) acc))))))

(define (today) (strftime "%Y-%m-%d" (localtime (current-time))))

(define (agenda-render! . line)
  (let* ((tasks (apply append (map file-tasks (agenda-org-files))))
         (dated (sort (filter task-date tasks) (lambda (a b) (string<? (task-date a) (task-date b)))))
         (now (today))
         (rows '()))                    ; (text . place), newest first
    (define (row! text . place) (set! rows (cons (cons text (and (pair? place) (car place))) rows)))
    (define (task-row! t prefix)
      (row! (string-append "  " prefix (task-state t) " " (task-title t))
            (list (task-path t) (task-line t))))
    (row! (string-append "Agenda " now "   Keys: Enter open  t state  d done  g again"))
    (unless (null? dated)
      (row! "")
      (for-each (lambda (t)
                  (task-row! t (string-append (if (string<? (task-date t) now) "! " "  ")
                                              (task-date t) "  " (task-project t) "  ")))
                dated))
    (let loop ((projects (delete-duplicates (map task-project (filter (lambda (t) (not (task-date t))) tasks)))))
      (unless (null? projects)
        (row! "")
        (row! (car projects))
        (for-each (lambda (t) (when (and (not (task-date t)) (string=? (task-project t) (car projects)))
                                (task-row! t "")))
                  tasks)
        (loop (cdr projects))))
    (when (null? tasks) (row! "") (row! "(nothing to do)"))
    (let ((rows (reverse rows)))
      (set! agenda-places (list->vector (map cdr rows)))
      (output-clear agenda-buffer)
      (output-append agenda-buffer (string-join (map car rows) "\n"))
      (let ((here (min (if (pair? line)
                           (car line)
                           (let first ((rs rows) (n 0))   ; the first task
                             (cond ((null? rs) 0) ((cdar rs) n) (else (first (cdr rs) (+ n 1))))))
                       (- (length rows) 1))))
        (goto-char (let walk ((rs rows) (n here) (pos 0))
                     (if (zero? n) pos (walk (cdr rs) (- n 1) (+ pos 1 (string-length (caar rs)))))))))))

(define-command (agenda)
  "Show the open tasks (TODO, NEXT, WAITING headings) of the .org files in
the agenda-folders on the *agenda* page: dated ones first, then by project."
  (output-buffer agenda-buffer #t)
  (agenda-render!))

(define (agenda-line)
  (let ((c (assq 'cursor (editor-context)))) (if c (cadr c) 0)))

(define (agenda-place)
  (let ((n (agenda-line)))
    (and (< n (vector-length agenda-places)) (vector-ref agenda-places n))))

(define-command (agenda-open)
  "Open the task on this line of the *agenda* page."
  (let ((p (agenda-place)))
    (if p (open-file (car p) (cadr p) 0) (message "No task on this line"))))

(define (agenda-set-state! new)
  ;; Change the keyword of the task on this line in its file.
  (let ((p (agenda-place)))
    (cond ((not p) (message "No task on this line"))
          ((let ((open (buffer-text (car p))))
             (and open (not (string=? open (call-with-input-file (car p) get-string-all*)))))
           (message "~a has unsaved changes; save it first" (abbreviate (car p))))
          (else
           (let* ((path (car p))
                  (lines (file-lines path))
                  (old (list-ref lines (cadr p)))
                  (m (string-match "^(\\*+ +)(TODO|NEXT|WAITING|DONE|CANCELLED)( +.*)$" old)))
             (if (not m)
                 (message "The heading moved; g reads the files again")
                 (let* ((state (match:substring m 2))
                        (next (or new (let ((r (member state agenda-open-states)))
                                        (if (and r (pair? (cdr r))) (cadr r) (car agenda-open-states)))))
                        (tmp (string-append path ".hubert-tmp")))
                   (list-set! lines (cadr p) (string-append (match:substring m 1) next (match:substring m 3)))
                   (call-with-output-file tmp
                     (lambda (port)
                       (set-port-encoding! port "UTF-8")
                       (display (string-join lines "\n") port)
                       (display "\n" port)))
                   (rename-file tmp path)
                   (agenda-render! (agenda-line))
                   (message "~a → ~a" state next))))))))

(define-command (agenda-cycle)
  "Next keyword for the task on this line: TODO, NEXT, WAITING, TODO …"
  (agenda-set-state! #f))

(define-command (agenda-done)
  "Mark the task on this line DONE."
  (agenda-set-state! "DONE"))

(define-command (agenda-refresh)
  "Read the agenda files again."
  (agenda-render! (agenda-line)))

(define-keymap agenda-map)
(bind-all! agenda-map
  "Enter" 'agenda-open
  "KeyT" 'agenda-cycle
  "KeyD" 'agenda-done
  "KeyG" 'agenda-refresh)
(set-buffer-keymap! agenda-buffer 'agenda-map)

(bind! global-map "Alt+KeyO KeyT" 'agenda)
