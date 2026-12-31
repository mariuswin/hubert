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
  (fields name list-paths fields-of hidden? records open rename delete))

(define *kinds* '())                    ; name -> kind, in definition order

(define (define-kind name . options)
  "Define kind NAME. Options: #:paths (a procedure returning the paths of
its things), #:fields (a procedure from a path to an alist of fields,
#f for a file that is not one of them), #:records (instead of those two: a procedure returning the things, alists,
when they are not a file each), #:hidden #t (the agent never sees it), and
what to do with one of its records R: #:open (a procedure of R; the file
opens without it), #:rename (of R and the new name; its return value is
ignored) and #:delete (of R; without it the file goes to the trash).
#:rename #f and #:delete #f: this kind has none."
  (define (opt key default)
    (let ((m (memq key options))) (if m (cadr m) default)))
  (set! *kinds*
        (append (remp (lambda (e) (eq? (car e) name)) *kinds*)
                (list (cons name (make-kind name
                                            (opt #:paths (lambda () '()))
                                            (opt #:fields (lambda (p) '()))
                                            (opt #:hidden #f)
                                            (opt #:records #f)
                                            (opt #:open open-record-file)
                                            (opt #:rename rename-record-file)
                                            (opt #:delete trash-record-file)))))))

(define (open-record-file r) (open-file (record-path r)))
(define (trash-record-file r) (trash-files (list (record-path r))))
(define (rename-record-file r name)
  "Give R's file the name NAME, keeping its ending unless NAME has one."
  (let* ((path (record-path r))
         (ending (let* ((n (path-last path)) (dot (string-rindex n #\.)))
                   (if (and dot (> dot 0) (not (string-suffix? (substring n dot) name))) (substring n dot) ""))))
    (rename-files (list (list path (string-append (path-parent path) "/" name ending))))))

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

(define-option note-folders '("~/notes")
  "Folders whose Markdown and Org files are notes.")

(define-kind 'note
  #:paths (lambda ()
            (append-map (lambda (d) (walk-files (expand-home d) '(".md" ".org"))) (option 'note-folders)))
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

;; page's bookmarks and history are plain records (its records.scm): a
;; bookmark is a file in ~/marks, a visit a line of ~/history.scm.
(define (read-record path)
  (let ((r (false-if-exception (call-with-input-file path read #:encoding "UTF-8"))))
    (if (and (list? r) (every pair? r)) r '())))

(define (record-string r key) (let ((v (assq-ref r key))) (if (string? v) v "")))

(define (web-url? url)
  (or (string-prefix-ci? "https://" url) (string-prefix-ci? "http://" url)))

(define (open-url r)
  (let ((url (record-string r 'url)))
    (if (web-url? url)
        (run-detached "xdg-open" url)
        (message "Not a web address: ~a" url))))

(define (rename-mark! r title)
  ;; Its title is its name; other fields and the file stay.
  (let* ((path (record-path r)) (tmp (string-append path ".hubert-tmp")))
    (call-with-output-file tmp
      (lambda (port)
        (write (map (lambda (e) (if (eq? (car e) 'title) (cons 'title title) e)) (read-record path)) port)
        (display "\n" port))              ; newline is a command here
      #:encoding "UTF-8")
    (rename-file tmp path)))

(define-kind 'mark
  #:paths (files "~/marks" ".scm")
  #:fields (lambda (path)
             (let ((r (read-record path)))
               (and (eq? (assq-ref r 'kind) 'mark) `((title . ,(record-string r 'title))
                 (url . ,(record-string r 'url))
                 (tags . ,(let ((t (assq-ref r 'tags))) (if (list? t) (map (lambda (x) (format "~a" x)) t) '())))
                 (changed . ,(mtime path))))))
  #:open open-url
  #:rename rename-mark!)

(define (visits)
  "page's history, newest first, each address once."
  (let ((seen (make-hash-table)))
    (filter-map
     (lambda (line)
       (let* ((r (false-if-exception (call-with-input-string line read)))
              (r (if (and (list? r) (every pair? r)) r '()))
              (url (record-string r 'url)))
         (and (not (string=? url "")) (not (hash-ref seen url))
              (begin
                (hash-set! seen url #t)
                `((title . ,(record-string r 'title)) (url . ,url)
                  (changed . ,(let ((t (false-if-exception
                                        (strptime "%Y-%m-%dT%H:%M:%S" (record-string r 'time)))))
                                (if t (car (mktime (car t))) 0))))))))
     (reverse (read-lines (expand-home "~/history.scm") 200000)))))

(define-kind 'visit
  #:hidden #t
  #:records visits
  #:open open-url
  #:rename #f
  #:delete #f)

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
        ((eq? key 'text) (let ((p (assq 'path r))) (if p (file-text (cdr p)) "")))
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
      (and (record-path r) (value-matches? (path-last (record-path r)) word))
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
         (keep (lambda (r) (and (for-all (lambda (pred) (pred r)) preds) r)))
         (records
          (append-map
           (lambda (k)
             (if (kind-records k)
                 (filter-map (lambda (r) (keep (cons (cons 'kind (kind-name k)) r))) ((kind-records k)))
                 (filter-map
                  (lambda (p)
                    (and (not (and (agent-call?) (agent-blocked-path? p)))
                         (let ((fields ((kind-fields-of k) p)))
                           (and fields (keep (append `((kind . ,(kind-name k)) (path . ,p)) fields))))))
                  ((kind-list-paths k)))))
           ks))
         (sorted (fold-left (lambda (rs s)
                              (list-sort (lambda (a b) ((sorting-less s) (record-ref a (sorting-key s))
                                                                         (record-ref b (sorting-key s))))
                                         rs))
                            records sorts)))
    (if (null? limits)
        sorted
        (let ((n (limiting-n (car limits))))
          (if (> (length sorted) n) (list-head sorted n) sorted)))))

;;; ----- a search as you type it --------------------------------------------

;; "note,mark guile tag:docs since:30d !draft sort:-changed limit:20"
;;
;;   note,mark        the kinds (first word; plurals too), else find-kinds
;;   guile            in any field, the name or the text
;;   "two words"      together
;;   tag:docs         in one field (tag and tags are the same)
;;   changed:<2025-01-01  size:>1000   compared: dates, ages, numbers
;;   since:30d before:2026-01-01
;;   !...             not
;;   sort:title sort:-changed          up, down

(define-option find-kinds '(note mark project)
  "The kinds a search looks in when it names none.")

(define (query-words text)
  "The words of TEXT; quotes keep spaces together."
  (let loop ((cs (string->list text)) (word '()) (quoted? #f) (out '()))
    (define (done) (if (null? word) out (cons (list->string (reverse word)) out)))
    (cond ((null? cs) (reverse (done)))
          ((char=? (car cs) #\") (loop (cdr cs) word (not quoted?) out))
          ((and (char-whitespace? (car cs)) (not quoted?)) (loop (cdr cs) '() #f (done)))
          (else (loop (cdr cs) (cons (car cs) word) quoted? out)))))

(define (kind-called word)
  "The kind WORD names, singular or plural, or #f."
  (find (lambda (k) (let ((n (symbol->string k)))
                      (or (string=? word n) (string=? word (string-append n "s"))
                          (string=? word (string-append n "es")))))
        (kinds)))

(define (field-of r key)
  ;; tag: finds tags, domain: domains.
  (or (record-ref r key) (record-ref r (symbol-append key 's))))

(define (compared key value)
  ;; changed:<2025-01-01, size:>1000
  (let* ((less? (char=? (string-ref value 0) #\<))
         (word (substring value 1))
         (n (or (string->number word) (age->seconds word))))
    (lambda (r) (let ((v (field-of r key))) (and (number? v) ((if less? < >) v n))))))

(define (query-clause word)
  (let ((m (string-match "^([a-z]+):(.+)$" word)))
    (cond ((and (> (string-length word) 1) (char=? (string-ref word 0) #\!))
           (let ((c (query-clause (substring word 1))))
             (if (or (sorting? c) (limiting? c)) (error 'q "! goes before a word or a field" word))
             (lambda (r) (not (if (string? c) (word-matches? r c) (c r))))))
          ((or (not m) (string-prefix? "//" (match:substring m 2))) word)
          (else
           (let ((key (string->symbol (match:substring m 1))) (value (match:substring m 2)))
             (case key
               ((since) (since value))
               ((before) (before value))
               ((limit) (limit (or (string->number value) (error 'q "limit: needs a number" value))))
               ((sort) (let* ((down? (char=? (string-ref value 0) #\-))
                              (field (string->symbol (if down? (substring value 1) value))))
                         (sort-by field (if down? (lambda (a b) (value<? b a)) value<?))))
               (else
                (if (and (> (string-length value) 1) (memv (string-ref value 0) '(#\< #\>)))
                    (compared key value)
                    (lambda (r) (value-matches? (field-of r key) value))))))))))

(define (value<? a b)
  (cond ((and (number? a) (number? b)) (< a b))
        ((and a b) (string-ci<? (format "~a" a) (format "~a" b)))
        (else (and b #t))))             ; without the field: first

(define (parse-query text)
  "TEXT as (kinds . clauses) for q."
  (let* ((words (query-words text))
         (named (if (pair? words)
                    (map kind-called (string-split (car words) #\,))
                    '(#f)))
         (kinds? (every values named)))
    (cons (if kinds? named (filter visible-kind (option 'find-kinds)))
          (map query-clause (if kinds? (cdr words) words)))))

(define (search text)
  "The records TEXT finds, written as on the *find* page:
\"note,mark guile tag:docs since:30d !draft sort:-changed\"."
  (let ((query (parse-query text))) (apply q (car query) (cdr query))))

;;; ----- what to do with a record -------------------------------------------

(define (kind-of r) (cdr (assq (record-ref r 'kind) *kinds*)))

(define (record-name r)
  "What R is called: its title, name or host."
  (or (find (lambda (v) (and (string? v) (not (string=? v ""))))
            (map (lambda (k) (record-ref r k)) '(title name host url)))
      (if (record-path r) (path-last (record-path r)) "?")))

(define (record-detail r)
  "Where R is: its address or its folder, and its tags."
  (let ((tags (tags r)))
    (string-append (or (record-ref r 'url)
                       (if (record-path r) (abbreviate (path-parent (record-path r))) ""))
                   (if (null? tags) "" (string-append "  " (string-join (map (lambda (t) (format "~a" t)) tags) " "))))))

(define (act action r)
  "Do ACTION (open or delete) with record R, as its kind does it."
  (let ((proc (case action
                ((open) (kind-open (kind-of r)))
                ((delete) (kind-delete (kind-of r)))
                (else (error 'act "expected open or delete" action)))))
    (if proc (proc r) (message "A ~a cannot be ~a" (record-ref r 'kind) (if (eq? action 'delete) "deleted" "opened")))))
