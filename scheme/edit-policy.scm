;;; Standalone experiment, not loaded by Hubert. A candidate still needs
;;; every normal consent check and a human answer. No editor operations.
(define-module (edit-policy)
  #:use-module (ice-9 regex)
  #:use-module (ice-9 match)
  #:use-module (srfi srfi-1)
  #:export (make-edit-policy))

(define (sensitive? path)
  (let ((lower (string-downcase path)))
    (any (lambda (word) (string-contains lower word))
         '("/." "pass" "secret" "credential" "token" "private" "key"
           "auth" "wallet" "env" "config" "ssh" "guard"))))

(define (project-id root)
  (and (string? root) (string-prefix? "/" root)
       (not (string=? root "/")) (not (sensitive? root))
       (string=? (canonicalize-path root) root)
       (let ((s (stat root)))
         (and (eq? 'directory (stat:type s))
              (list (string-copy root) (stat:dev s) (stat:ino s))))))

;; Start with existing, non-executable prose directly under docs/ only.
(define (ordinary-document? root path)
  (let ((prefix (string-append root "/docs/")))
    (and (string? path) (string-prefix? prefix path)
         (string-match "^[A-Za-z0-9][A-Za-z0-9_-]*\\.(md|txt)$"
                       (substring path (string-length prefix)))
         (not (sensitive? path))
         (string=? path (canonicalize-path path))
         (let ((s (lstat path)))
           (and (eq? 'regular (stat:type s)) (= 1 (stat:nlink s))
                (zero? (logand #o7111 (stat:perms s))))))))

(define (plain-replacement? text old new)
  (and (every string? (list text old new))
       (not (string-null? old)) (not (string-null? new))
       (not (string=? old new))
       (let ((at (string-contains text old)))
         (and at (not (string-contains text old (+ at 1))) ; overlaps too
              (let ((after (string-append (substring text 0 at) new
                                          (substring text (+ at (string-length old))))))
                ;; Even a partial replacement may form a permission marker.
                (not (any (lambda (marker)
                            (or (string-contains text marker)
                                (string-contains after marker)))
                          '("#:ai" "register-command!" "define-command"))))))))

;; One instance per temporary session. Only a trusted caller supplies the
;; canonical project, editor snapshot and guard/permission verdicts, never
;; model arguments. These checks are a snapshot, not race-safe authority.
(define (make-edit-policy)
  (let ((active #f))
    (lambda args
      (match args
        (('reset! . _) (set! active #f) #f)
        (('opt-in! . roots)
         (set! active #f)
         (when (= 1 (length roots))
           (set! active (false-if-exception (project-id (car roots)))))
         (and active #t))
        (('candidate? root path 'clean 'unblocked 'unchanged text old new)
         (and active
              (false-if-exception
               (and (equal? active (project-id root))
                    (ordinary-document? root path)
                    (plain-replacement? text old new)))))
        (_ #f)))))
