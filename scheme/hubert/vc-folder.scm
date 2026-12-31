;;; vc-folder.scm: the history of a jj repository as a folder of plain
;;; files, .vc in the project: working/ has a diff per changed file, log/ a
;;; folder per change with its message and its diffs. Moving, renaming,
;;; saving and deleting there are the commands (DESIGN.md, "The vc folder").
;;;
;;; There is no command per gesture. Hubert remembers what it wrote (.state);
;;; after a file operation in .vc (or when you open or refresh it) it
;;; compares the folder with that, runs the jj commands that explain the
;;; difference (vcf-plan), and writes the folder again from what jj says.
;;; So it does not matter which program moved a file.
;;;
;;; What would be lost by writing it again (an edited diff jj refused) goes
;;; to .vc/kept/.

(use-modules (ice-9 textual-ports) (ice-9 ftw))

(define-option vc-folder-changes 100
  "How many changes the .vc folder shows.")

;; A diff longer than this is cut in its file (moving it moves all of it).
(define vcf-longest 200000)

;;; ----- text ---------------------------------------------------------------

(define (vcf-read path)
  ;; The text of PATH as it is, bytes that are not UTF-8 replaced; #f.
  (false-if-exception
   (call-with-input-file path
     (lambda (p)
       (set-port-encoding! p "UTF-8")
       (set-port-conversion-strategy! p 'substitute)
       (get-string-all p)))))

(define (vcf-put path text)
  ;; Write TEXT to PATH unless that is what it has.
  (unless (equal? (vcf-read path) text)
    (vcf-mkdir (path-parent path))
    (call-with-output-file path
      (lambda (p) (set-port-encoding! p "UTF-8") (put-string p text)))))

(define (vcf-mkdir dir)
  (unless (file-exists? dir) (vcf-mkdir (path-parent dir)) (mkdir dir)))

(define (vcf-hash text) (string-hash text (expt 2 60)))

(define (vcf-lines text) (string-split text #\newline))

(define (vcf-split text mark)
  ;; The parts of TEXT between the MARKs.
  (let loop ((i 0) (acc '()))
    (let ((j (string-contains text mark i)))
      (if j
          (loop (+ j (string-length mark)) (cons (substring text i j) acc))
          (reverse (cons (substring text i) acc))))))

;;; ----- what jj says -------------------------------------------------------

(define-record-type change
  (fields id commit stamp bookmarks description files)) ; files: ((name text path ...) ...)

(define vcf-record "\x1e%change%")
(define vcf-field "\x1f%field%")

(define vcf-template
  (string-append
   "\"\\x1e%change%\" ++ "
   (string-join '("change_id" "commit_id" "author.timestamp().local().format(\"%Y-%m-%d %H%M\")"
                  "local_bookmarks.map(|b| b.name()).join(\" \")" "description" "self.diff().git()")
                " ++ \"\\x1f%field%\" ++ ")))

(define (vcf-diff-paths text)
  ;; The files a git diff of one file is about: the new name first.
  (let loop ((ls (vcf-lines text)) (new #f) (old #f))
    (define (after prefix) (string-trim-right (substring (car ls) (string-length prefix)) #\return))
    (cond
     ((or (null? ls) (string-prefix? "@@" (car ls)))
      (cond ((or new old) (delete-duplicates (filter values (list new old))))
            ;; No +++ (a mode, a binary, an empty file): a/NAME b/NAME.
            ((string-match "^diff --git a/(.*) b/(.*)$" (or (find (lambda (l) (string-prefix? "diff --git " l)) (vcf-lines text)) ""))
             => (lambda (m)
                  (let* ((all (match:substring m 0)) (n (quotient (- (string-length all) 16) 2)))
                    ;; The two halves, as a name may have " b/" in it.
                    (list (if (and (> n 0) (string=? (substring all 13 (+ 13 n)) (substring all (+ 16 n))))
                              (substring all 13 (+ 13 n))
                              (match:substring m 2))))))
            (else '())))
     ((string-prefix? "+++ b/" (car ls)) (loop (cdr ls) (after "+++ b/") old))
     ((string-prefix? "--- a/" (car ls)) (loop (cdr ls) new (after "--- a/")))
     ((string-prefix? "rename to " (car ls)) (loop (cdr ls) (after "rename to ") old))
     ((string-prefix? "rename from " (car ls)) (loop (cdr ls) new (after "rename from ")))
     (else (loop (cdr ls) new old)))))

(define (vcf-files diff)
  ;; ((name text path ...) ...) of a git diff of many files.
  (filter-map
   (lambda (part)
     (let* ((text (string-append "diff --git " part))
            (text (if (string-suffix? "\n" text) text (string-append text "\n")))
            (paths (vcf-diff-paths text)))
       (and (pair? paths)
            (cons* (string-append (car paths) ".diff")
                   (if (> (string-length text) vcf-longest)
                       (string-append (format "(the first ~a of ~a characters)\n" vcf-longest (string-length text))
                                      (substring text 0 (+ 1 (or (string-rindex text #\newline 0 vcf-longest) (- vcf-longest 1)))))
                       text)
                   paths))))
   (cdr (vcf-split (string-append "\n" diff) "\ndiff --git "))))

(define (vcf-parse text)
  ;; The changes in what jj printed for vcf-template.
  (filter-map
   (lambda (record)
     (let ((f (vcf-split record vcf-field)))
       (and (>= (length f) 6)
            (make-change (list-ref f 0) (list-ref f 1) (list-ref f 2) (string-tokenize (list-ref f 3))
                         (string-trim-right (list-ref f 4))
                         (vcf-files (string-join (list-tail f 5) vcf-field))))))
   (cdr (vcf-split text vcf-record))))

(define (vcf-jj root command)
  ;; What `jj COMMAND` prints in ROOT, as one string; #f if it fails.
  (let* ((port (open-pipe* OPEN_READ "sh" "-c"
                           (string-append "cd " (shell-quote root) " && exec jj --no-pager --color never " command " 2>/dev/null")))
         (_ (begin (set-port-encoding! port "UTF-8") (set-port-conversion-strategy! port 'substitute)))
         (text (get-string-all port)))
    (and (eqv? 0 (status:exit-val (close-pipe port))) text)))

(define (vcf-changes root)
  ;; The working copy's change, then the others, newest first; #f.
  (let* ((log (lambda (revs)
                (vcf-jj root (string-append "log --no-graph -r " (shell-quote revs) " -T " (shell-quote vcf-template)))))
         (now (log "@"))
         (rest (and now (log (format "latest((::@ | mutable()) ~~ @ ~~ root(), ~a)" (option 'vc-folder-changes))))))
    (and now rest (append (vcf-parse now) (vcf-parse rest)))))

;;; ----- names and messages -------------------------------------------------

(define (vcf-title description)
  ;; A folder's name for DESCRIPTION: its first line.
  (let* ((l (string-trim-both (car (vcf-lines description))))
         (l (string-map (lambda (c) (if (or (char=? c #\/) (char<? c #\space)) #\- c)) l)))
    (cond ((string-null? l) "(no description)")
          ((> (string-length l) 80) (string-trim-right (substring l 0 80)))
          (else l))))

(define (vcf-untitle name)
  ;; What a folder's NAME says without its date.
  (let ((m (string-match "^[0-9]{4}-[0-9]{2}-[0-9]{2}( [0-9]{4})?( |$)" name)))
    (string-trim-both (if m (substring name (match:end m)) name))))

(define (vcf-names changes)
  ;; ((id . folder) ...), every folder another one.
  (let loop ((cs changes) (acc '()))
    (if (null? cs)
        acc
        (let* ((c (car cs))
               (name (string-append (change-stamp c) " " (vcf-title (change-description c))))
               (name (if (find (lambda (e) (string=? (cdr e) name)) acc)
                         (string-append name " " (substring (change-id c) 0 8))
                         name)))
          (loop (cdr cs) (cons (cons (change-id c) name) acc))))))

(define (vcf-message description bookmarks)
  (string-append description "\n"
                 (if (null? bookmarks) "" (string-append "\nbookmarks: " (string-join bookmarks " ") "\n"))))

(define (vcf-parse-message text)
  ;; (description bookmark ...)
  (let* ((ls (vcf-lines (string-trim-right text))) (end (last ls)))
    (if (string-prefix? "bookmarks:" end)
        (cons (string-trim-right (string-join (drop-right ls 1) "\n"))
              (string-tokenize (substring end 10)))
        (list (string-trim-right text)))))

;;; ----- the folder ---------------------------------------------------------

;; What was written: ((id folder commit message (name hash path ...) ...) ...),
;; the working copy's id being "@" and its folder "working".
(define (vcf-state changes)
  (let ((names (vcf-names (cdr changes))))
    (map (lambda (c)
           (let ((now? (eq? c (car changes))))
             (cons* (if now? "@" (change-id c))
                    (if now? "working" (string-append "log/" (cdr (assoc (change-id c) names))))
                    (change-commit c)
                    (if (and now? (string-null? (change-description c)) (null? (change-bookmarks c)))
                        #f
                        (vcf-message (change-description c) (change-bookmarks c)))
                    (map (lambda (f) (cons* (car f) (vcf-hash (cadr f)) (cddr f))) (change-files c)))))
         changes)))

(define (vcf-load vc)
  (let ((s (false-if-exception (call-with-input-file (string-append vc "/.state") read))))
    (if (list? s) s '())))

(define (vcf-walk dir)
  ;; ((name . text) ...) of the files below DIR.
  (let walk ((prefix ""))
    (append-map
     (lambda (name)
       (let* ((rel (string-append prefix name)) (path (string-append dir "/" rel))
              (st (false-if-exception (lstat path))))
         (case (and st (stat:type st))
           ((directory) (walk (string-append rel "/")))
           ((regular) (list (cons rel (or (vcf-read path) ""))))
           (else '()))))
     (or (scandir (string-append dir "/" prefix) (lambda (n) (not (member n '("." ".."))))) '()))))

(define vcf-old-names (make-hash-table)) ; (vc . folder) -> id, of folders renamed since

(define (vcf-disk vc)
  ;; What is there now: ((id folder message (name . text) ...) ...); id #f
  ;; for a folder you made.
  (define (entry id folder)
    (let* ((files (vcf-walk (string-append vc "/" folder)))
           (own (assoc ".id" files)))
      (cons* (or id
                 (and own (string-trim-both (cdr own)))
                 ;; Saved from a window that still had the old name.
                 (and (assoc "message" files) (hash-ref vcf-old-names (cons vc folder))))
             folder
             (let ((m (assoc "message" files))) (and m (cdr m)))
             (remp (lambda (f) (member (car f) '(".id" "message"))) files))))
  (append
   (if (file-exists? (string-append vc "/working")) (list (entry "@" "working")) '())
   (map (lambda (n) (entry #f (string-append "log/" n)))
        (or (scandir (string-append vc "/log")
                     (lambda (n) (and (not (string-prefix? "." n)) (file-is-directory? (string-append vc "/log/" n)))))
            '()))))

;;; ----- from the difference to jj commands ---------------------------------

(define (vcf-fileset path)
  ;; PATH as jj's name for exactly this file.
  (string-append "root-file:\""
                 (string-concatenate (map (lambda (c) (if (memv c '(#\" #\\)) (string #\\ c) (string c))) (string->list path)))
                 "\""))

(define (vcf-paths paths)
  (string-concatenate (map (lambda (p) (string-append " " (shell-quote (vcf-fileset p)))) (delete-duplicates paths))))

;; Run by jj as the "diff editor" for a part of a change: on the right side
;; it leaves the left one with the patch applied.
(define vcf-apply-script
  "l=$1 r=$2 p=$3; shift 3
for f in \"$@\"; do
  rm -rf \"$r/$f\"
  if [ -e \"$l/$f\" ]; then mkdir -p \"$(dirname \"$r/$f\")\" && cp -p \"$l/$f\" \"$r/$f\" && chmod u+w \"$r/$f\" || exit 1; fi
done
cd \"$r\" && GIT_CEILING_DIRECTORIES=\"$(dirname \"$r\")\" git apply --recount --whitespace=nowarn \"$p\"")

(define (vcf-tool patch paths)
  ;; The options that make jj take only what the file PATCH says.
  (define (toml s) (string-append "'''" s "'''"))
  (string-append
   " --tool hubert-part --config " (shell-quote "merge-tools.hubert-part.program=\"sh\"")
   " --config " (shell-quote
                 (string-append "merge-tools.hubert-part.edit-args=["
                                (string-join (map toml (append (list "-c" vcf-apply-script "sh" "$left" "$right" patch) paths)) ", ")
                                "]"))))

;; A step: what it does in words, the jj commands (without "jj"), what must
;; still be as it was shown ((id name) for a diff, (id #f) for a message,
;; (id #t) for all of a change), and the files of .vc it uses up.
(define-record-type step (fields what commands needs uses))

(define (vcf-plan vc old disk write-patch)
  ;; (steps . problems) for the folder VC, written as OLD and now DISK.
  ;; (WRITE-PATCH text) saves a patch for vcf-tool and returns its path.
  (let* ((steps '()) (problems '())
         (add! (lambda (what commands needs uses) (set! steps (cons (make-step what commands needs uses) steps))))
         (problem! (lambda (fmt . args) (set! problems (cons (apply format #f fmt args) problems))))
         ;; Folders with the id of another one are copies: only the first counts.
         (disk (let loop ((ds (sort disk (lambda (a b)
                                           ;; The one still called as written first.
                                           (let ((named? (lambda (d) (let ((o (assoc (car d) old))) (and o (string=? (cadr o) (cadr d)))))))
                                             (and (named? a) (not (named? b)))))))
                          (seen '()) (acc '()))
                 (cond ((null? ds) (reverse acc))
                       ((and (car (car ds)) (member (car (car ds)) seen)) (loop (cdr ds) seen acc))
                       (else (loop (cdr ds) (cons (car (car ds)) seen) (cons (car ds) acc))))))
         (known (lambda (id) (assoc id old)))
         (name-of-change (lambda (id) (if (string=? id "@") "the working copy" (format #f "\"~a\"" (vcf-untitle (path-last (cadr (known id))))))))
         (files-of (lambda (e) (cddddr e)))
         ;; The diffs that are gone from where they were: (id name hash path ...).
         (missing (append-map
                   (lambda (o)
                     (let ((d (assoc (car o) disk)))
                       (filter-map (lambda (f) (and (not (and d (assoc (car f) (cdddr d)))) (cons (car o) f)))
                                   (files-of o))))
                   old))
         (moves '()))                   ; (from to patch-text-or-#f names paths uses)
    (define (move! from to text name paths use)
      (set! moves (cons (list from to text name paths use) moves)))
    ;; 1. Diffs that are where they were not.
    (for-each
     (lambda (d)
       (let* ((to (or (car d) (cadr d))) (o (and (car d) (known (car d)))))
         (for-each
          (lambda (f)
            (let* ((name (car f)) (hash (vcf-hash (cdr f))) (was (and o (assoc name (files-of o))))
                   (use (string-append vc "/" (cadr d) "/" name))
                   (gone (find (lambda (m) (= (caddr m) hash)) missing)))
              (cond
               ((and was (= (cadr was) hash)) #t)
               (was (problem! "~a: the diffs show what is, edit the file itself, or save a part of the diff in another change" name))
               (gone
                (set! missing (delq gone missing))
                (unless (equal? (car gone) to)
                  (move! (car gone) to #f (cadr gone) (cdddr gone) use)))
               ((not (string-suffix? ".diff" name)) #f)
               ;; A copy of one that is still there says nothing.
               ((any (lambda (e) (any (lambda (g) (= (cadr g) hash)) (files-of e))) old) #f)
               (else
                ;; A part of a diff, saved here.
                (let* ((paths (vcf-diff-paths (cdr f)))
                       (from (and (pair? paths)
                                  (find (lambda (e) (and (not (equal? (car e) to))
                                                         (assoc (string-append (car paths) ".diff") (files-of e))))
                                        old))))
                  (if from
                      (move! (car from) to (cdr f) (string-append (car paths) ".diff") paths use)
                      (problem! "~a: no change shown here has a diff of that file" name)))))))
          (cdddr d))))
     disk)
    (set! moves (reverse moves))
    ;; 2. Messages, a folder's name being the first line of one.
    (for-each
     (lambda (d)
       (let ((o (and (car d) (known (car d)))))
         (when o
           (let* ((id (car o)) (was (vcf-parse-message (or (cadddr o) "")))
                  (now (if (caddr d) (vcf-parse-message (caddr d)) was))
                  (renamed (and (not (string=? id "@"))
                                (not (string=? (cadr d) (cadr o)))
                                (not (hash-ref vcf-old-names (cons vc (cadr d))))
                                (let ((t (vcf-untitle (path-last (cadr d)))))
                                  (and (not (string-null? t))
                                       (not (string=? t (vcf-untitle (path-last (cadr o)))))
                                       t))))
                  (text (if (and renamed (string=? (car now) (car was)))
                            (string-join (cons renamed (cdr (vcf-lines (car now)))) "\n")
                            (car now))))
             (unless (string=? text (car was))
               (add! (format #f "describe ~a" (name-of-change id))
                     (list (string-append "describe -r " (shell-quote id) " -m " (shell-quote text)))
                     (list (list id #f)) (list (string-append vc "/" (cadr d) "/message"))))
             (let ((new (lset-difference string=? (cdr now) (cdr was)))
                   (gone (lset-difference string=? (cdr was) (cdr now))))
               (when (or (pair? new) (pair? gone))
                 (add! (format #f "bookmarks of ~a" (name-of-change id))
                       (append (map (lambda (b) (string-append "bookmark delete " (shell-quote b))) gone)
                               (map (lambda (b) (string-append "bookmark set --allow-backwards -r " (shell-quote id) " " (shell-quote b))) new))
                       (list (list id #f)) (list (string-append vc "/" (cadr d) "/message")))))))))
     disk)
    ;; 3. The moves, all between the same two changes at once.
    (let ((tos (delete-duplicates (map cadr moves))))
      (for-each
       (lambda (to)
         (let* ((here (filter (lambda (m) (equal? (cadr m) to)) moves))
                (new? (not (known to)))
                (d (find (lambda (d) (equal? (or (car d) (cadr d)) to)) disk))
                (whole (remp caddr here)) (parts (filter caddr here))
                (froms (delete-duplicates (map car here)))
                (text (if (and new? (caddr d))
                          (car (vcf-parse-message (caddr d)))
                          (and new? (vcf-untitle (path-last (cadr d))))))
                (paths (lambda (ms) (append-map (lambda (m) (list-ref m 4)) ms)))
                (part (lambda (ms) (vcf-tool (write-patch (string-concatenate (map caddr ms))) (paths ms))))
                (squash (lambda (from into)
                          (let ((mine (lambda (ms) (filter (lambda (m) (equal? (car m) from)) ms))))
                            (append
                             (map (lambda (ms)
                                    (string-append "squash -u --keep-emptied --from " (shell-quote from) " --into " (shell-quote into)
                                                   (if (caddr (car ms)) (part ms) "") (vcf-paths (paths ms))))
                                  (filter pair? (list (mine whole) (mine parts)))))))))
           (add! (format #f "~a to ~a" (string-join (map (lambda (m) (list-ref m 3)) here) ", ")
                         (if new? (format #f "a new change \"~a\"" (car (vcf-lines text))) (name-of-change to)))
                 (cond ((not new?) (append-map (lambda (f) (squash f to)) froms))
                       ((and (equal? froms '("@")) (or (null? whole) (null? parts)))
                        (list (string-append "commit -m " (shell-quote text) (if (pair? parts) (part parts) "") (vcf-paths (paths here)))))
                       (else
                        (cons (string-append "new --no-edit --insert-before @ -m " (shell-quote text))
                              (append-map (lambda (f) (squash f "@-")) froms))))
                 (append (map (lambda (m) (list (car m) (list-ref m 3))) here))
                 (map (lambda (m) (list-ref m 5)) here))))
       tos))
    ;; 4. Diffs that are nowhere any more, 5. changes whose folder is.
    (when (or (null? old) (file-exists? (string-append vc "/log")) (pair? disk))
      (for-each
       (lambda (o)
         (let ((mine (filter (lambda (m) (equal? (car m) (car o))) missing)))
           (cond
            ((not (assoc (car o) disk))
             ;; Without working/ nothing is thrown away: it is written again.
             (unless (string=? (car o) "@")
               (add! (format #f "abandon ~a" (name-of-change (car o)))
                     (list (string-append "abandon " (shell-quote (car o))))
                     (list (list (car o) #t)) '())))
            ((pair? mine)
             (add! (format #f "~a ~a from ~a" (if (string=? (car o) "@") "discard" "remove")
                           (string-join (map cadr mine) ", ") (name-of-change (car o)))
                   (list (string-append "restore --changes-in " (shell-quote (car o)) (vcf-paths (append-map cdddr mine))))
                   (map (lambda (m) (list (car m) (cadr m))) mine) '())))))
       old))
    (cons (reverse steps) (reverse problems))))

(define (vcf-stale old now needs)
  ;; The first of NEEDS that is no longer as shown (OLD, against NOW), or #f.
  (find (lambda (n)
          (let ((a (assoc (car n) old)) (b (assoc (car n) now)))
            (not (and a b
                      (case (cadr n)
                        ((#f) (equal? (cadddr a) (cadddr b)))
                        ((#t) (equal? (map cadr (cddddr a)) (map cadr (cddddr b))))
                        (else (equal? (assoc (cadr n) (cddddr a)) (assoc (cadr n) (cddddr b)))))))))
        needs))

;;; ----- writing it ---------------------------------------------------------

(define (vcf-delete-tree dir)
  (for-each (lambda (n)
              (let ((p (string-append dir "/" n)))
                (if (eq? 'directory (stat:type (lstat p))) (vcf-delete-tree p) (delete-file p))))
            (scandir dir (lambda (n) (not (member n '("." ".."))))))
  (rmdir dir))

(define (vcf-prune dir)
  ;; The folders below DIR with nothing in them go.
  (for-each (lambda (n)
              (let ((p (string-append dir "/" n)))
                (when (eq? 'directory (stat:type (lstat p)))
                  (vcf-prune p)
                  (when (null? (scandir p (lambda (n) (not (member n '("." "..")))))) (rmdir p)))))
            (scandir dir (lambda (n) (not (member n '("." "..")))))))

(define (vcf-keep! vc path)
  ;; PATH, which nothing knows, to kept/.
  (let ((dir (string-append vc "/kept")))
    (vcf-mkdir dir)
    (let loop ((i 1))
      (let ((to (string-append dir "/" (if (= i 1) "" (format #f "~a " i)) (path-last path))))
        (if (file-exists? to) (loop (+ i 1)) (rename-file path to))))))

(define (vcf-write! vc old changes used)
  ;; Make VC what CHANGES are; USED are files of it that are done with.
  ;; Returns how many files went to kept/.
  (let* ((state (vcf-state changes)) (disk (vcf-disk vc)) (kept 0)
         (hashes (make-hash-table)))
    (define (known! e)
      (when (cadddr e) (hash-set! hashes (vcf-hash (cadddr e)) #t))
      (for-each (lambda (f) (hash-set! hashes (cadr f) #t)) (cddddr e)))
    (define (away! path)
      ;; Its text is in jj, or was used, or is kept.
      (cond ((or (member path used) (hash-ref hashes (vcf-hash (or (vcf-read path) "")))) (delete-file path))
            (else (set! kept (+ kept 1)) (vcf-keep! vc path))))
    (for-each known! old)
    (for-each known! state)
    (vcf-mkdir (string-append vc "/log"))
    ;; Folders that are called otherwise now, then those that are no more.
    (for-each
     (lambda (d)
       (let* ((e (and (car d) (assoc (car d) state))) (from (string-append vc "/" (cadr d))))
         (cond
          ((and e (string=? (cadr d) (cadr e))) #t)
          ((and e (not (file-exists? (string-append vc "/" (cadr e)))))
           (rename-file from (string-append vc "/" (cadr e)))
           (hash-set! vcf-old-names (cons vc (cadr d)) (car e))
           (%request (list 'path-moved from (string-append vc "/" (cadr e)))))
          ;; A folder you made, waiting for its diffs.
          ((and (not (car d)) (null? (cdddr d))) #t)
          (else
           (for-each (lambda (f) (away! (string-append from "/" (car f)))) (cdddr d))
           (when (caddr d) (away! (string-append from "/message")))
           (when (file-exists? from) (vcf-delete-tree from))))))
     disk)
    (for-each
     (lambda (e c)
       (let ((dir (string-append vc "/" (cadr e))) (want (map car (change-files c))))
         (vcf-mkdir dir)
         (for-each (lambda (f)
                     (unless (or (member (car f) '(".id" "message")) (member (car f) want))
                       (away! (string-append dir "/" (car f)))))
                   (vcf-walk dir))
         (vcf-prune dir)
         (unless (string=? (car e) "@") (vcf-put (string-append dir "/.id") (string-append (car e) "\n")))
         (let ((put (lambda (path text)
                      (let ((there (vcf-read path)))
                        (when (and there (not (string=? there text))) (away! path))
                        (vcf-put path text)))))
           (when (cadddr e) (put (string-append dir "/message") (cadddr e)))
           (for-each (lambda (f) (put (string-append dir "/" (car f)) (cadr f))) (change-files c)))))
     state changes)
    (let ((port (open-output-file (string-append vc "/.state"))))
      (set-port-encoding! port "UTF-8")
      (write state port)
      (close-port port))
    kept))

(define (vcf-ignore! root)
  ;; git and jj never track .vc, and searches of the project skip it.
  (let ((git (vcf-jj root "git root")))
    (when git
      (let* ((file (string-append (string-trim-right git) "/info/exclude")) (text (or (vcf-read file) "")))
        (unless (member ".vc/" (vcf-lines text))
          (vcf-put file (string-append text (if (or (string-null? text) (string-suffix? "\n" text)) "" "\n") ".vc/\n")))))))

;;; ----- all of it ----------------------------------------------------------

;; What was done in this session, newest first: (root what before after
;; commit), the jj operations before and after it and the working copy's
;; commit then. `jj undo` would not do: it takes back the last operation,
;; which may be the snapshot of an edit in your files.
(define vcf-done '())

(define (vcf-operation root)
  (vcf-jj root "op log --ignore-working-copy --no-graph -n 1 -T id"))

(define (vcf-sync! root ask?)
  ;; Carry out what was done in ROOT's .vc and write it again; a line about
  ;; it, or #f when there was nothing to do. ASK?: before anything runs.
  (let* ((vc (string-append root "/.vc")) (old (vcf-load vc))
         (patches '())
         (write-patch (lambda (text)
                        (let ((p (format #f "~a/.patch-~a" vc (length patches))))
                          (vcf-put p text)
                          (set! patches (cons p patches))
                          p)))
         (plan (if (null? old) '(()) (vcf-plan vc old (vcf-disk vc) write-patch)))
         (steps (car plan))
         (go? (or (null? steps)
                  (not (or ask? (> (length (filter (lambda (s) (string-prefix? "abandon" (step-what s))) steps)) 1)))
                  (confirm (format #f "Carry out ~a in jj?" (counted (length steps) "change"))
                           (string-join (map step-what steps) "\n") "Carry out")))
         (failed #f) (done '()) (used '()) (before #f) (ran? #f))
    (vcf-ignore! root)
    (when (and go? (pair? steps))
      ;; All of it is about what was shown; is that still so?
      (let* ((now (vcf-changes root)) (state (and now (vcf-state now))))
        (cond ((not now) (set! failed "jj does not answer"))
              ((find (lambda (s) (vcf-stale old state (step-needs s))) steps)
               => (lambda (s) (set! failed (format #f "~a: changed meanwhile, look again" (step-what s)))))))
      (set! before (vcf-operation root))
      (let loop ((ss steps))
        (when (and (pair? ss) (not failed))
          (let ((s (car ss)))
            (let run ((cs (step-commands s)))
              (if (null? cs)
                  (begin (set! done (cons (step-what s) done))
                         (set! used (append (step-uses s) used))
                         (loop (cdr ss)))
                  (let-values (((lines code) (sh-lines root (string-append "jj --no-pager --color never " (car cs)))))
                    (if (eqv? code 0)
                        (begin (set! ran? #t) (run (cdr cs)))
                        (set! failed (format #f "~a: ~a" (step-what s)
                                             (or (find (lambda (l) (string-prefix? "Error:" l)) lines)
                                                 (if (pair? lines) (car lines) "jj failed"))))))))))))
    (when ran?
      (set! vcf-done (cons (list root (if (pair? done) (string-join (reverse done) "; ") "a part of it") before
                                 (vcf-operation root)
                                 (vcf-jj root "log --ignore-working-copy --no-graph -r @ -T commit_id"))
                           vcf-done)))
    (let* ((changes (vcf-changes root)) (kept (if changes (vcf-write! vc old changes used) 0)))
      (for-each (lambda (p) (false-if-exception (delete-file p))) patches)
      (let ((problems (append (if failed (list failed) '()) (cdr plan)
                              (if (> kept 0) (list (format #f "~a in .vc/kept" (counted kept "file"))) '())
                              (if changes '() '("jj does not answer")))))
        (cond ((pair? problems) (string-join problems "; "))
              ((pair? done) (string-append "jj: " (string-join (reverse done) "; ")))
              (else #f))))))

(define (vcf-root path)
  ;; The project of a PATH in a .vc folder (or of the folder itself), or #f.
  (let ((i (and (string? path) (string-contains (string-append path "/") "/.vc/"))))
    (and i (file-exists? (string-append (substring path 0 i) "/.jj")) (substring path 0 i))))

(define (vcf-done! root)
  ;; After a file operation in ROOT's .vc, once it has said what it did.
  (later (window-id)
    (lambda ()
      (let ((said (vcf-sync! root #f)) (shown (dired-directory)))
        (when (equal? (vcf-root shown) root)
          (if (file-exists? shown) (dired-do 'reload) (open-folder (string-append root "/.vc/log"))))
        (when said (message "~a" said))))))

(add-hook! 'files-changed
  (lambda (paths)
    (for-each vcf-done! (delete-duplicates (filter-map vcf-root paths)))))
(add-hook! 'file-saved
  (lambda (path)
    (let ((root (vcf-root path)))
      (when root (vcf-done! root)))))
(add-hook! 'after-command
  (lambda (name)
    (when (eq? name 'dired-refresh)
      (let ((root (vcf-root (dired-directory))))
        (when root (vcf-done! root))))))

(define-command (vc-folder)
  "Show the history of this jj repository as a folder: .vc/working has your
changes, a diff per file, .vc/log a folder per change. Move, rename, edit
and delete there: Hubert runs jj for it."
  (let* ((here (current-directory*)) (root (or (vcf-root here) (let ((r (repository-of here))) (and r (eq? (cdr r) 'jj) (car r))))))
    (cond
     ((not root) (message "No jj repository here (a git one: jj git init --colocate)"))
     ((not (vcf-jj root "root")) (message "jj does not answer (is it installed?)"))
     (else
      (vcf-mkdir (string-append root "/.vc"))
      (set! changes-root root)
      (set! changes-vcs 'jj)
      (let ((said (vcf-sync! root #t)))
        (open-folder (string-append root "/.vc") (string-append root "/.vc/working"))
        (when said (message "~a" said)))))))

(define (vcf-undo! root)
  ;; Take back the last thing done in ROOT's .vc; a line about it. jj goes
  ;; back to before it, then gets what you changed in your files since.
  (let ((e (find (lambda (e) (string=? (car e) root)) vcf-done)))
    (if (not e)
        "Nothing done in this folder to take back"
        (let* ((now (vcf-jj root "log --no-graph -r @ -T commit_id"))
               (since (and now (vcf-jj root "op log --ignore-working-copy --no-graph -n 500 -T 'id ++ \" \" ++ description.first_line() ++ \"\\n\"'")))
               (since (and since (take-while (lambda (l) (not (string-prefix? (cadddr e) l))) (vcf-lines since))))
               (typed (and now (vcf-jj root (string-append "diff --name-only --from " (list-ref e 4) " --to " now)))))
          (cond
           ((not typed) "Not taken back: jj does not answer")
           ((not (every (lambda (l) (string-suffix? " snapshot working copy" l)) since))
            "Not taken back: jj was used since. See jj op log")
           (else
            (let* ((paths (remp string-null? (vcf-lines typed)))
                   (commands (cons (string-append "op restore " (caddr e))
                                   (if (null? paths) '() (list (string-append "restore --from " now (vcf-paths paths))))))
                   (failed (any (lambda (c)
                                  (let-values (((lines code) (sh-lines root (string-append "jj --no-pager --color never " c))))
                                    (and (not (eqv? code 0)) (if (pair? lines) (car lines) "jj failed"))))
                                commands))
                   (vc (string-append root "/.vc")) (changes (vcf-changes root)))
              ;; What is in the folder is not a wish any more: only write it again.
              (when changes (vcf-write! vc (vcf-load vc) changes '()))
              (set! vcf-done (delq e vcf-done))
              ;; The one before it is the last thing that happened again.
              (let ((before (find (lambda (e) (string=? (car e) root)) vcf-done)))
                (when before
                  (set! vcf-done
                        (map (lambda (x) (if (eq? x before)
                                             (list (car x) (cadr x) (caddr x) (vcf-operation root) (list-ref x 4))
                                             x))
                             vcf-done))))
              (if failed (string-append "Only partly taken back: " failed) (string-append "Taken back: " (cadr e))))))))))

(define-command (vc-undo)
  "In a .vc folder: take back what you did there last. Only that: what you
changed in your files meanwhile stays."
  (let ((root (vcf-root (or (dired-directory) (current-file)))))
    (if (not root)
        (message "Undo in the file browser works in .vc folders")
        (let ((said (vcf-undo! root)))
          (dired-do 'reload)
          (message "~a" said)))))

(define (diff-place lines n)
  ;; (path line) in the new file for line N of the diff LINES, or #f.
  (let loop ((ls lines) (i 0) (path #f) (at #f))
    (let ((here (and path at (list path (max 0 (- at 1))))))
      (cond
       ((or (null? ls) (> i n)) here)
       ((string-prefix? "diff --git " (car ls)) (loop (cdr ls) (+ i 1) #f #f))
       ((and (not at) (string-prefix? "+++ b/" (car ls))) (loop (cdr ls) (+ i 1) (substring (car ls) 6) at))
       ((string-match "^@@ -[0-9,]+ \\+([0-9]+)" (car ls))
        => (lambda (m)
             (let ((start (string->number (match:substring m 1))))
               ;; On the @@ line itself: where the hunk starts.
               (if (= i n) (and path (list path (max 0 (- start 1)))) (loop (cdr ls) (+ i 1) path start)))))
       ((= i n) here)
       ((and at (or (string-null? (car ls)) (memv (string-ref (car ls) 0) '(#\space #\+)))) (loop (cdr ls) (+ i 1) path (+ at 1)))
       (else (loop (cdr ls) (+ i 1) path at))))))

(define (diff-goto)
  ;; In a diff of a .vc folder: go to the line at the cursor in the file
  ;; itself; #f elsewhere.
  (let* ((file (current-file)) (root (and file (string-suffix? ".diff" file) (vcf-root file)))
         (c (and root (assq 'cursor (editor-context))))
         (place (and c (diff-place (vcf-lines (or (buffer-text file) "")) (cadr c)))))
    (and place
         (begin (open-file (string-append root "/" (car place)) (cadr place) 0) #t))))

(bind! global-map "Alt+Shift+KeyG" 'vc-folder)
(bind! dired-map "Ctrl+KeyZ" 'vc-undo)
