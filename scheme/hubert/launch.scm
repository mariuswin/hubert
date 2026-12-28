;;; launch.scm -- start programs from Hubert.
;;;
;;; Alt+O A (launch) lists the installed applications, read from the
;;; .desktop files in $XDG_DATA_HOME and $XDG_DATA_DIRS. The one picked
;;; starts on its own, outside Hubert (closing Hubert leaves it running),
;;; and its window opens where the window manager puts new windows: beside
;;; Hubert's. A program that wants a terminal runs in (option 'terminal).

(use-modules (ice-9 ftw) (ice-9 rdelim))

(define-option terminal "foot"
  "The terminal for programs that need one (full-screen programs, and
applications whose .desktop file says Terminal=true).")

(define (application-dirs)
  "The applications folders, the first one winning for a file name."
  (map (lambda (d) (string-append d "/applications"))
       (cons (or (getenv "XDG_DATA_HOME")
                 (string-append (or (getenv "HOME") "") "/.local/share"))
             (string-split (or (getenv "XDG_DATA_DIRS") "/usr/local/share:/usr/share")
                           #\:))))

(define (desktop-entry file)
  "The keys of FILE's [Desktop Entry] group, as an alist."
  (define (read-entry port)
    (let loop ((in-entry #f) (keys '()))
      (let ((line (read-line port)))
        (cond ((eof-object? line) keys)
              ((string-prefix? "[" line)
               (loop (string=? (string-trim-both line) "[Desktop Entry]") keys))
              ((and in-entry (string-index line #\=))
               => (lambda (i)
                    (loop in-entry
                          (cons (cons (string-trim-both (substring line 0 i))
                                      (string-trim-both (substring line (+ i 1))))
                                keys))))
              (else (loop in-entry keys))))))
  (call-with-input-file file read-entry #:encoding "UTF-8"))

(define (exec-command exec)
  "EXEC from a .desktop file as a shell command: field codes (%f, %U, ...)
dropped, %% as %."
  (let loop ((cs (string->list exec)) (out '()))
    (cond ((null? cs) (string-trim-both (list->string (reverse out))))
          ((and (char=? (car cs) #\%) (pair? (cdr cs)))
           (loop (cddr cs) (if (char=? (cadr cs) #\%) (cons #\% out) out)))
          (else (loop (cdr cs) (cons (car cs) out))))))

(define (applications)
  "The installed applications as (name command terminal? comment), by name."
  (let ((seen (make-hash-table)) (apps '()))
    (for-each
     (lambda (dir)
       (for-each
        (lambda (f)
          (unless (hash-ref seen f)
            (hash-set! seen f #t)
            (let* ((keys (false-if-exception
                          (desktop-entry (string-append dir "/" f))))
                   (key (lambda (k) (and keys (assoc-ref keys k)))))
              (when (and keys
                         (equal? (key "Type") "Application")
                         (key "Name") (key "Exec")
                         (not (equal? (key "NoDisplay") "true"))
                         (not (equal? (key "Hidden") "true")))
                (set! apps (cons (list (key "Name") (exec-command (key "Exec"))
                                       (equal? (key "Terminal") "true")
                                       (or (key "Comment") ""))
                                 apps))))))
        (or (false-if-exception
             (scandir dir (lambda (f) (string-suffix? ".desktop" f))))
            '())))
     (application-dirs))
    (sort apps (lambda (a b) (string-ci<? (car a) (car b))))))

(define (short text)
  "TEXT cut to 40 characters, so a long comment leaves the name in view."
  (if (> (string-length text) 40)
      (string-append (string-trim-right (substring text 0 39)) "…")
      text))

(define (start-program command)
  "Run the shell COMMAND detached from Hubert."
  (system* "sh" "-c" (string-append "(" command ") </dev/null >/dev/null 2>&1 &")))

(define-command (launch)
  "Start an installed program; its window opens beside Hubert's."
  (let ((app (pick "Program" 'mode 'orderless
                   'items (map (lambda (a) (candidate (car a) a (short (cadddr a))))
                               (applications)))))
    (when app
      (start-program (if (caddr app)
                         (string-append (option 'terminal) " -e " (cadr app))
                         (cadr app)))
      (message "Started ~a" (car app)))))

(bind! global-map "Alt+KeyO KeyA" 'launch)
