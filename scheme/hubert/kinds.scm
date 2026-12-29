;;; kinds.scm: kinds and q, the one search over your things.
;;;
;;; A kind is a folder plus a few procedures: how to list its things and
;;; which fields they have (the machine spec, "Kinds"). A thing is a
;;; record, an alist: ((kind . note) (path . "...") (title . "...") ...).
;;; Fields are read from the files themselves; nothing is copied.
;;;
;;;   (q 'note "guile")                          a word in any field or the text
;;;   (q 'note (field 'tags "guix") (since "30d") (sort-by 'changed >))
;;;   (map title (q 'note "picker"))
;;;
;;; While the agent calls (agent-call? is true), kinds marked hidden (pass)
;;; do not exist, and no kind lists anything under ~/pass.

(use-modules ((ice-9 ftw) #:select (scandir))
             ((ice-9 rdelim) #:select (read-line))
             ((ice-9 regex) #:select (string-match match:substring)))

(define agent-call? (make-parameter #f))

(define-record-type kind
  (fields name list-paths fields-of hidden?))

(define *kinds* '())                    ; name -> kind, in definition order

(define (define-kind name . options)
  "Define kind NAME. Options: #:paths (a procedure returning the paths of
its things), #:fields (a procedure from a path to an alist of fields),
#:hidden #t (the agent never sees it)."
  (define (opt key default)
    (let ((m (memq key options))) (if m (cadr m) default)))
  (set! *kinds*
        (append (remp (lambda (e) (eq? (car e) name)) *kinds*)
                (list (cons name (make-kind name
                                            (opt #:paths (lambda () '()))
                                            (opt #:fields (lambda (p) '()))
                                            (opt #:hidden #f)))))))

(define (visible-kind name)
  (let ((e (assq name *kinds*)))
    (and e (not (and (agent-call?) (kind-hidden? (cdr e)))) (cdr e))))

(define (kinds)
  "The names of the kinds you (or, while it calls, the agent) can search."
  (filter visible-kind (map car *kinds*)))

;;; ----- paths --------------------------------------------------------------

(define (expand-home path)
  (if (and (> (string-length path) 0) (char=? (string-ref path 0) #\~))
      (string-append (home-directory) (substring path 1 (string-length path)))
      path))

(define (pass-folder) (string-append (home-directory) "/pass"))

(define (under? path dir)
  (or (string=? path dir)
      (and (> (string-length path) (string-length dir))
           (string=? (substring path 0 (+ 1 (string-length dir))) (string-append dir "/")))))

(define (secret-path? path)
  "Whether PATH is in the password store (also through a symlink)."
  (let ((real (or (false-if-exception (canonicalize-path path)) path)))
    (or (under? path (pass-folder)) (under? real (pass-folder)))))

(define *agent-path-guards* '())

(define (add-agent-path-guard! proc)
  "Keep paths from the agent: PROC gets an absolute path and returns true
for one the agent may not read, propose edits in or find with q (as
~/pass always is). Schemer adds one for private folders."
  (set! *agent-path-guards* (cons proc *agent-path-guards*)))

(define (agent-blocked-path? path)
  "Whether the agent may not see PATH: in ~/pass, or refused by a guard
from add-agent-path-guard!."
  (or (secret-path? path)
      (let ((real (or (false-if-exception (canonicalize-path path)) path)))
        (let loop ((gs *agent-path-guards*))
          (and (pair? gs)
               (or ((car gs) path) ((car gs) real) (loop (cdr gs))))))))

(define max-walk 20000)

(define (walk-files root suffixes)
  "The files below ROOT ending in one of SUFFIXES (all with '()), hidden
folders skipped, at most max-walk."
  (let ((out '()) (n 0))
    (let walk ((dir root))
      (let ((names (or (false-if-exception (scandir dir)) '())))
        (for-each
         (lambda (name)
           (unless (or (member name '("." "..")) (char=? (string-ref name 0) #\.) (>= n max-walk))
             (let* ((p (string-append dir "/" name))
                    (st (false-if-exception (lstat p))))
               (cond ((not st))
                     ((eq? (stat:type st) 'directory) (walk p))
                     ((and (eq? (stat:type st) 'regular)
                           (or (null? suffixes) (exists (lambda (s) (string-suffix? s name)) suffixes)))
                      (set! n (+ n 1))
                      (set! out (cons p out)))))))
         names)))
    (reverse out)))

(define (files root . suffixes)
  "A #:paths procedure: the files below ROOT (~ allowed) with SUFFIXES."
  (lambda () (walk-files (expand-home root) suffixes)))

(define (mtime path)
  (let ((st (false-if-exception (stat path)))) (if st (stat:mtime st) 0)))

(define (read-lines path n)
  "The first N lines of PATH."
  (or (false-if-exception
       (call-with-input-file path
         (lambda (port)
           (let loop ((i 0) (acc '()))
             (let ((l (and (< i n) (read-line port))))
               (if (or (not l) (eof-object? l)) (reverse acc) (loop (+ i 1) (cons l acc))))))))
      '()))

(define (file-text path)
  (or (false-if-exception (call-with-input-file path (lambda (p) (get-string-all* p)))) ""))

(define (get-string-all* port)
  (let loop ((acc '()))
    (let ((l (read-line port)))
      (if (eof-object? l) (join-strings (reverse acc) "\n") (loop (cons l acc))))))

;;; ----- the built-in kinds -------------------------------------------------

(define (strip s) (string-trim-both s))

(define (note-title path lines)
  (or (exists (lambda (l)
                (cond ((string-match "^#\\+[Tt][Ii][Tt][Ll][Ee]:[ \t]*(.*)$" l) => (lambda (m) (strip (match:substring m 1))))
                      ((string-match "^(#+|\\*+)[ \t]+(.*)$" l) => (lambda (m) (strip (match:substring m 2))))
                      (else #f)))
              lines)
      (let ((n (path-last path)))
        (let ((dot (string-rindex n #\.))) (if dot (substring n 0 dot) n)))))

(define (split-tags s)
  (filter (lambda (t) (not (string=? t "")))
          (map strip (string-split (string-map (lambda (c) (if (memv c '(#\, #\:)) #\space c)) s) #\space))))

(define (note-tags lines)
  (or (exists (lambda (l)
                (cond ((string-match "^#\\+[Ff][Ii][Ll][Ee][Tt][Aa][Gg][Ss]:(.*)$" l) => (lambda (m) (split-tags (match:substring m 1))))
                      ((string-match "^[Tt]ags:(.*)$" l)
                       => (lambda (m) (split-tags (string-delete (lambda (c) (memv c '(#\[ #\]))) (match:substring m 1)))))
                      (else #f)))
              lines)
      '()))

(define-kind 'note
  #:paths (files "~/notes" ".md" ".org")
  #:fields (lambda (path)
             (let ((lines (read-lines path 30)))
               `((title . ,(note-title path lines))
                 (tags . ,(note-tags lines))
                 (changed . ,(mtime path))))))

(define-kind 'file
  #:paths (lambda () (walk-files (project-root (current-directory*)) '()))
  #:fields (lambda (path)
             `((name . ,(path-last path))
               (folder . ,(path-parent path))
               (size . ,(let ((st (false-if-exception (stat path)))) (if st (stat:size st) 0)))
               (changed . ,(mtime path)))))

;; Projects: the folders under the project-folders with .git or .jj, the
;; most recently worked on first (by .git/index, .jj's working copy or the
;; folder itself). Symlinks are skipped so a project shows up once.
(define-option project-folders '("~/Sync/Code")
  "Folders whose subfolders with .git or .jj are projects.")

(define (project-changed dir)
  (max (mtime (string-append dir "/.git/index"))
       (mtime (string-append dir "/.jj/working_copy"))
       (mtime dir)))

(define (project-paths)
  "The projects, most recently changed first."
  (let ((found
         (apply append
                (map (lambda (root)
                       (let ((r (expand-home root)))
                         (filter-map
                          (lambda (name)
                            (let ((d (string-append r "/" name)))
                              (and (not (string-prefix? "." name))
                                   (let ((st (false-if-exception (lstat d))))
                                     (and st (eq? (stat:type st) 'directory)))
                                   (or (file-exists? (string-append d "/.git"))
                                       (file-exists? (string-append d "/.jj")))
                                   d)))
                          (or (false-if-exception (scandir r)) '()))))
                     (option 'project-folders)))))
    (map car (sort (map (lambda (d) (cons d (project-changed d))) found)
                   (lambda (a b) (> (cdr a) (cdr b)))))))

(define-kind 'project
  #:paths project-paths
  #:fields (lambda (path)
             `((name . ,(path-last path))
               (changed . ,(project-changed path)))))

;; Sites: folders of a project (itself or one level down) with a wrangler
;; config, Cloudflare's: name, title (a SITE_NAME var), domains (route
;; patterns and custom domains) and the project they belong to.
(define (site-config dir)
  (find file-exists?
        (map (lambda (n) (string-append dir "/" n))
             '("wrangler.toml" "wrangler.jsonc" "wrangler.json"))))

(define (site-paths)
  (apply append
         (map (lambda (p)
                (filter site-config
                        (cons p (filter-map
                                 (lambda (n)
                                   (let ((d (string-append p "/" n)))
                                     (and (not (string-prefix? "." n))
                                          (not (member n '("node_modules" "target")))
                                          (file-is-directory? d)
                                          d)))
                                 (or (false-if-exception (scandir p)) '())))))
              (project-paths))))

(define (config-values lines key)
  ;; The quoted values of KEY = "v" (toml) or "KEY": "v" (json) in LINES.
  (filter-map (lambda (l)
                (let ((m (string-match (string-append "\"?" key "\"? *[=:] *\"([^\"]*)\"") l)))
                  (and m (match:substring m 1))))
              lines))

(define-kind 'site
  #:paths site-paths
  #:fields (lambda (dir)
             (let* ((lines (read-lines (site-config dir) 400))
                    (name (let ((v (config-values lines "name"))) (if (pair? v) (car v) (path-last dir))))
                    (title (let ((v (config-values lines "SITE_NAME"))) (if (pair? v) (car v) name))))
               `((name . ,name)
                 (title . ,title)
                 (domains . ,(append (config-values lines "pattern")
                                     (config-values lines "custom_domain")))
                 (project . ,(path-last (let loop ((d dir))
                                          (if (or (file-exists? (string-append d "/.git"))
                                                  (file-exists? (string-append d "/.jj"))
                                                  (string=? d "/"))
                                              d
                                              (loop (path-parent d))))))
                 (changed . ,(mtime (site-config dir)))))))

;; Passwords: an encrypted .age file with a readable .scm record beside it.
;; The record holds host, user and tags, never the password.
(define-kind 'pass
  #:hidden #t
  #:paths (lambda ()
            (map (lambda (p) (string-append (substring p 0 (- (string-length p) 4)) ".scm"))
                 (walk-files (pass-folder) '(".age"))))
  #:fields (lambda (path)
             (let ((rec (or (false-if-exception (call-with-input-file path read)) '())))
               `((host . ,(or (and (list? rec) (assq-ref rec 'host)) (path-last path)))
                 (user . ,(or (and (list? rec) (assq-ref rec 'user)) ""))
                 (tags . ,(or (and (list? rec) (assq-ref rec 'tags)) '()))
                 (changed . ,(mtime path))))))

;;; ----- searching ----------------------------------------------------------

;; A clause is a word (a string), a predicate on records, a sort or a limit.
(define-record-type sorting (fields key less))
(define-record-type limiting (fields n))

(define (record-ref r key)
  (cond ((assq key r) => cdr)
        ((eq? key 'text) (file-text (cdr (assq 'path r))))
        (else #f)))

(define (title r) "A record's title." (record-ref r 'title))
(define (tags r) "A record's tags." (or (record-ref r 'tags) '()))
(define (changed r) "When a record's file changed (seconds since 1970)." (record-ref r 'changed))
(define (record-path r) "A record's file." (record-ref r 'path))

(define (value-matches? v word)
  (cond ((string? v) (string-contains-ci v word))
        ((symbol? v) (string-contains-ci (symbol->string v) word))
        ((number? v) (string=? (number->string v) word))
        ((list? v) (exists (lambda (x) (value-matches? x word)) v))
        (else #f)))

(define (field key value)
  "Records whose field KEY contains VALUE (a string; any of a list's items)."
  (lambda (r) (value-matches? (record-ref r key) value)))

(define (age->seconds s)
  ;; "30d", "12h", "2w", "1y", or a date "2026-12-01".
  (let ((m (string-match "^([0-9]+)([hdwmy])$" s)))
    (if m
        (- (current-time)
           (* (string->number (match:substring m 1))
              (case (string-ref (match:substring m 2) 0)
                ((#\h) 3600) ((#\d) 86400) ((#\w) 604800) ((#\m) 2592000) (else 31536000))))
        (let ((d (false-if-exception (strptime "%Y-%m-%d" s))))
          (if d (car (mktime (car d))) (error 'since "expected an age like 30d or a date like 2026-12-01" s))))))

(define (since age)
  "Records changed after AGE (\"30d\", \"12h\", \"2w\", or \"2026-12-01\")."
  (let ((t (age->seconds age))) (lambda (r) (>= (or (changed r) 0) t))))

(define (before age)
  "Records changed before AGE."
  (let ((t (age->seconds age))) (lambda (r) (< (or (changed r) 0) t))))

(define (sort-by key less) "Sort by field KEY with LESS (< > string<? ...)." (make-sorting key less))
(define (limit n) "At most N records." (make-limiting n))

(define (word-matches? r word)
  (or (exists (lambda (e) (and (not (eq? (car e) 'path)) (value-matches? (cdr e) word))) r)
      (value-matches? (path-last (record-path r)) word)
      (string-contains-ci (record-ref r 'text) word)))

(define (q kind . clauses)
  "Search KIND (a symbol, or a list of them) for records matching every
clause: a word (any field, the name or the text), (field 'key \"value\"),
(since \"30d\"), (before \"2026-01-01\"), or a predicate; (sort-by 'key <)
and (limit n) order and cut the result."
  (let* ((names (if (list? kind) kind (list kind)))
         (ks (map (lambda (n)
                    (or (visible-kind n)
                        (error 'q (format "there is no kind ~a; there are ~a" n (kinds)))))
                  names))
         (preds (map (lambda (c) (if (string? c) (lambda (r) (word-matches? r c)) c))
                     (filter (lambda (c) (or (string? c) (procedure? c))) clauses)))
         (sorts (filter sorting? clauses))
         (limits (filter limiting? clauses))
         (records
          (apply append
                 (map (lambda (k)
                        (filter-map
                         (lambda (p)
                           (and (not (and (agent-call?) (agent-blocked-path? p)))
                                (let ((r (append `((kind . ,(kind-name k)) (path . ,p)) ((kind-fields-of k) p))))
                                  (and (for-all (lambda (pred) (pred r)) preds) r))))
                         ((kind-list-paths k))))
                      ks)))
         (sorted (fold-left (lambda (rs s)
                              (list-sort (lambda (a b) ((sorting-less s) (record-ref a (sorting-key s))
                                                                         (record-ref b (sorting-key s))))
                                         rs))
                            records sorts)))
    (if (null? limits)
        sorted
        (let ((n (limiting-n (car limits))))
          (if (> (length sorted) n) (list-head sorted n) sorted)))))
