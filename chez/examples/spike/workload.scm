;; Portable workload (Chez and Guile): format a file-browser listing and
;; look keys up in a keymap. Needs (make-table), (table-ref t k),
;; (table-set! t k v) and (now-ms) from the prelude.

(define (human-size n)
  (cond ((< n 1024) (string-append (number->string n) "B"))
        ((< n (* 1024 1024))
         (string-append (number->string (quotient (* n 10) 1024)) "e-1K"))
        (else (string-append (number->string (quotient n (* 1024 1024))) "M"))))

(define (pad s width)
  (let ((n (string-length s)))
    (if (>= n width) s (string-append s (make-string (- width n) #\space)))))

;; entry: #(name size mtime dir?)
(define (format-entry e)
  (string-append
   "  "
   (pad (if (vector-ref e 3)
            (string-append (vector-ref e 0) "/")
            (vector-ref e 0))
        40)
   (pad (human-size (vector-ref e 1)) 8)
   (number->string (vector-ref e 2))))

(define (format-listing entries)
  (let loop ((i 0) (acc '()))
    (if (= i (vector-length entries))
        (reverse acc)
        (loop (+ i 1) (cons (format-entry (vector-ref entries i)) acc)))))

(define (make-entries n)
  (let ((v (make-vector n)))
    (do ((i 0 (+ i 1))) ((= i n) v)
      (vector-set! v i
        (vector (string-append "file-" (number->string i) ".txt")
                (* i 37) (+ 1700000000 i) (= 0 (remainder i 7)))))))

(define (make-keymap)
  (let ((t (make-table)))
    (for-each (lambda (k) (table-set! t k (string->symbol (string-append "cmd-" k))))
              '("Ctrl+KeyS" "Ctrl+KeyO" "Ctrl+Shift+KeyO" "Ctrl+KeyP" "Ctrl+KeyF"
                "Ctrl+Shift+KeyF" "Alt+KeyO KeyB" "Ctrl+KeyZ" "Ctrl+KeyY" "Ctrl+KeyC"
                "Ctrl+KeyV" "Ctrl+KeyX" "F2" "Delete" "Enter" "Backspace"
                "Ctrl+KeyH" "Ctrl+KeyR" "Ctrl+Shift+KeyN" "Alt+ArrowUp"))
    t))

(define keys '#("Ctrl+KeyS" "F2" "Enter" "KeyQ" "Ctrl+Shift+KeyO" "Alt+KeyO KeyB"))

(define (lookup-loop km n)
  (let loop ((i 0) (hits 0))
    (if (= i n)
        hits
        (loop (+ i 1)
              (if (table-ref km (vector-ref keys (remainder i 6))) (+ hits 1) hits)))))

(define (bench name thunk reps)
  (thunk)
  (let ((t0 (now-ms)))
    (do ((i 0 (+ i 1))) ((= i reps)) (thunk))
    (let ((ms (/ (- (now-ms) t0) reps)))
      (display name) (display ": ")
      (display (/ (round (* ms 1000)) 1000.0)) (display " ms") (newline))))

(define entries (make-entries 10000))
(define km (make-keymap))
(bench "format 10k listing lines" (lambda () (format-listing entries)) 20)
(bench "1M keymap lookups" (lambda () (lookup-loop km 1000000)) 5)
(bench "build 10k entries" (lambda () (make-entries 10000)) 20)

;; Logic-heavy: natural-order comparison written in Scheme, char by char,
;; used to sort 10k names (what a Scheme file browser would do).
(define (digit? c) (and (char>=? c #\0) (char<=? c #\9)))
(define (natural<? a b)
  (let ((la (string-length a)) (lb (string-length b)))
    (let loop ((i 0) (j 0))
      (cond ((= i la) (< j lb))
            ((= j lb) #f)
            (else
             (let ((ca (string-ref a i)) (cb (string-ref b j)))
               (if (and (digit? ca) (digit? cb))
                   (let num ((i2 i) (na 0))
                     (if (and (< i2 la) (digit? (string-ref a i2)))
                         (num (+ i2 1) (+ (* na 10) (- (char->integer (string-ref a i2)) 48)))
                         (let numb ((j2 j) (nb 0))
                           (if (and (< j2 lb) (digit? (string-ref b j2)))
                               (numb (+ j2 1) (+ (* nb 10) (- (char->integer (string-ref b j2)) 48)))
                               (cond ((< na nb) #t) ((> na nb) #f) (else (loop i2 j2)))))))
                   (let ((xa (char-downcase ca)) (xb (char-downcase cb)))
                     (cond ((char<? xa xb) #t)
                           ((char>? xa xb) #f)
                           (else (loop (+ i 1) (+ j 1))))))))))))
(define names
  (let loop ((i 0) (acc '()))
    (if (= i 10000) acc
        (loop (+ i 1) (cons (string-append "File-" (number->string (remainder (* i 7919) 10007)) "b.txt") acc)))))
(bench "natural sort 10k names" (lambda () (sort-list names natural<?)) 10)
(define (fib n) (if (< n 2) n (+ (fib (- n 1)) (fib (- n 2)))))
(bench "fib 27 (calls, arithmetic)" (lambda () (fib 27)) 5)
