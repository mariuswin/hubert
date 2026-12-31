;;; help.scm: Hubert describes itself. Everything it knows is read from the
;;; running editor (the registries in core.scm, the procedures themselves),
;;; so your own init.scm is described like the built-in parts.
;;;
;;;   F1          then a key: what it runs, and in which keymap
;;;   Shift+F1    pick a command, option, keymap, hook or procedure
;;;   Ctrl+F1     the keys that work here
;;;
;;; On the *help* page Enter follows the name at the cursor, Backspace goes
;;; back.

(define help-buffer "*help*")
(define help-shown #f)                  ; (title . text)
(define help-back '())                  ; the pages before it

(define (help-show! title text)
  "Show TEXT (Markdown) under TITLE on the *help* page. Backspace there
goes back to the page before."
  (when (and help-shown (not (string=? (car help-shown) title)))
    (set! help-back (cons help-shown help-back)))
  (help-draw! (cons title text)))

(define (help-draw! page)
  (set! help-shown page)
  (output-buffer help-buffer)
  (output-type help-buffer "help.md")
  (output-clear help-buffer)
  (output-append help-buffer (string-append "# " (car page) "\n\n" (cdr page)))
  (output-buffer help-buffer #t)
  (goto-char 0))                        ; the text went in above the cursor

;;; ----- keys ---------------------------------------------------------------

(define (same-keys? a b)
  ;; "Shift+Ctrl+KeyZ" and "Ctrl+Shift+KeyZ" are the same key.
  (define (parts key)
    (let ((plus (string-rindex key #\+ 0 (max 0 (- (string-length key) 1)))))
      (if plus
          (cons (substring key (+ plus 1))
                (sort (string-split (string-downcase (substring key 0 plus)) #\+) string<?))
          (list key))))
  (equal? (map parts (string-tokenize a)) (map parts (string-tokenize b))))

(define (keymaps-of context buffer)
  "The names of the keymaps searched, first to last, when CONTEXT has the
focus; BUFFER is the name of the page you are on, or #f."
  (let ((own (and buffer (assoc buffer *buffer-keymaps*))))
    (append (if (and own (eq? context 'text)) (cdr own) '())
            (keymap-stack context))))

(define (key-layers keys context buffer)
  "What KEYS is bound to in each keymap searched there: ((keymap . command)
...). The first one runs."
  (filter-map (lambda (name)
                (let* ((km (assq name *keymaps*))
                       (b (and km (find (lambda (b) (same-keys? (car b) keys))
                                        (keymap-bindings (cdr km))))))
                  (and b (cons name (cdr b)))))
              (keymaps-of context buffer)))

(define (doc-of-command name)
  (let ((c (find-command name))) (if c (first-sentence (command-doc c)) "")))

(define-command (describe-key)
  "Press a key to see what it runs, without running it: the command, the
keymap it is bound in, and what the same key does below that. In a picker the
answer is a message, so the picker stays open."
  (message "Describe which key?")
  (let* ((answer (await 'read-key))     ; (keys context buffer-or-#f)
         (keys (car answer))
         (context (cadr answer))
         (label (key-label keys))
         (layers (key-layers keys context (caddr answer))))
    (cond
     ((null? layers) (message "~a is not bound here" label))
     ((not (eq? context 'text))
      (message "~a: ~a. ~a" label (cdar layers) (doc-of-command (cdar layers))))
     (else
      (message "~a: ~a" label (cdar layers))
      (help-show! label
        (string-append
         (format "Runs `~a`, from `~a`.\n" (cdar layers) (caar layers))
         (string-concatenate
          (map (lambda (l) (format "Without that, `~a` from `~a`.\n" (cdr l) (car l)))
               (cdr layers)))
         "\n" (or (help-text (cdar layers)) "")))))))

(define (table-cell s)
  (string-join (string-split (string-map (lambda (c) (if (char=? c #\newline) #\space c)) s) #\|)
               "\\|"))

(define (keymap-table km)
  ;; The bindings of keymap KM, the most recent last.
  (string-append
   "| Key | Command | What it does |\n|---|---|---|\n"
   (string-concatenate
    (map (lambda (b)
           (format "| ~a | `~a` | ~a |\n" (table-cell (key-label (car b))) (cdr b)
                   (table-cell (doc-of-command (cdr b)))))
         (reverse (keymap-bindings km))))))

(define-command (describe-keys)
  "Every key that works where you are, keymap by keymap in the order they
are searched."
  (let* ((ctx (or (editor-context) '()))
         (context (if (assq 'folder ctx) 'dired 'text))
         (name (assq 'name ctx)))
    (help-show! "Keys here"
      (string-concatenate
       (filter-map (lambda (n)
                     (let ((km (assq n *keymaps*)))
                       (and km (format "## ~a\n\n~a\n" n (keymap-table (cdr km))))))
                   (keymaps-of context (and name (cadr name))))))))

;;; ----- names --------------------------------------------------------------

(define (keys-with-maps name)
  ;; ((keys . keymap) ...) for command NAME.
  (append-map (lambda (km)
                (filter-map (lambda (b) (and (eq? (cdr b) name) (cons (car b) (car km))))
                            (keymap-bindings (cdr km))))
              *keymaps*))

(define (code-block text) (string-append "```scheme\n" (string-trim-right text) "\n```\n"))

(define (source-section name)
  (let ((source (definition-of name)))
    (if source (string-append "\n## Source\n\n" (code-block source)) "")))

(define (help-command c)
  (let ((keys (keys-with-maps (command-name c))))
    (string-append
     (if (eq? (command-kind c) 'builtin) "A built-in command (carried out in Rust).\n\n" "A command.\n\n")
     (command-doc c) "\n\n"
     (if (null? keys)
         "No key runs it.\n"
         (string-concatenate
          (map (lambda (k) (format "- ~a, in `~a`\n" (key-label (car k)) (cdr k))) keys)))
     (if (null? (command-params c)) "" (format "\nIt asks for: ~a.\n" (string-join (map symbol->string (command-params c)) ", ")))
     (case (command-ai c)
       ((free) "\nThe agent may run it.\n")
       ((ask) "\nThe agent may run it once you agree.\n")
       (else "")))))

(define (help-option o)
  (string-append
   "An option.\n\n" (opt-doc o) "\n\n"
   (format "- Now: `~s`\n" (opt-value o))
   (if (equal? (opt-value o) (opt-default o)) "" (format "- Default: `~s`\n" (opt-default o)))
   (if (opt-choices o) (format "- Choices: ~a\n" (string-join (map (lambda (c) (format "`~s`" c)) (opt-choices o)) ", ")) "")
   "\nIn `init.scm`:\n\n"
   (code-block (format "(set-option! '~a ~a)" (opt-name o)
                       (let ((v (opt-value o)))
                         (if (or (symbol? v) (pair? v) (null? v)) (format "'~s" v) (format "~s" v)))))))

(define (help-keymap name km)
  (let ((contexts (filter-map (lambda (s) (and (memq name (cdr s)) (format "~a" (car s)))) *keymap-stacks*))
        (pages (filter-map (lambda (b) (and (eq? (cadr b) name) (format "`~a`" (car b)))) *buffer-keymaps*)))
    (string-append
     "A keymap.\n\n"
     (if (null? contexts) "" (format "Searched in: ~a.\n" (string-join contexts ", ")))
     (if (null? pages) "" (format "Used by the page ~a.\n" (string-join pages ", ")))
     "\n" (keymap-table km))))

(define (help-hook name)
  (let ((procs (hashtable-ref *hooks* name '()))
        (doc (assq name *hook-docs*)))
    (string-append
     "A hook.\n\n" (if doc (string-append (cadr doc) "\n\n") "")
     (if (null? procs)
         "Nothing is on it.\n"
         (string-append (format "~a on it, in this order:\n\n" (length procs))
                        (string-concatenate
                         (map (lambda (p) (format "- ~a\n" (procedure-label p))) procs)))))))

(define (procedure-label p)
  ;; Its name, or where it is written.
  (let* ((source (and (compiled-procedure? p) (program-source p 0)))
         (file (and source (source:file source))))
    (cond ((procedure-name p) => (lambda (n) (format "`~a`" n)))
          (file (format "a procedure in ~a, line ~a" (basename file) (+ 1 (source:line source))))
          (else "a procedure"))))

(define (help-procedure name p)
  (string-append
   "A procedure.\n\n"
   (code-block (let ((args (false-if-exception (procedure-arguments-text p))))
                 (string-append "(" (symbol->string name) (or args "") ")")))
   "\n" (or (procedure-documentation p) "It has no description.") "\n"))

(define (procedure-arguments-text p)
  ;; " a b [c] . rest", from what the compiler kept.
  (let* ((a (or ((@ (ice-9 session) procedure-arguments) p) '()))
         (get (lambda (k) (or (assq-ref a k) '())))
         (words (append (map (lambda (s) (format "~a" s)) (get 'required))
                        (map (lambda (s) (format "[~a]" s)) (get 'optional))
                        (map (lambda (k) (format "[~s ~a]" (car k) (keyword->symbol (car k)))) (get 'keyword))
                        (let ((r (assq-ref a 'rest))) (if r (list "." (format "~a" r)) '())))))
    (string-concatenate (map (lambda (w) (string-append " " w)) words))))

(define (help-text name)
  "Everything NAME (a symbol) is, as Markdown, or #f when it is nothing: a
command, an option, a keymap, a hook, a procedure or a variable."
  (let* ((c (find-command name))
         (o (hashtable-ref *options* name #f))
         (km (assq name *keymaps*))
         (hook? (or (assq name *hook-docs*) (hashtable-ref *hooks* name #f)))
         (v (module-variable (current-module) name))
         (value (and v (variable-bound? v) (variable-ref v)))
         (parts (filter values
                        (list (and c (help-command c))
                              (and o (help-option o))
                              (and km (help-keymap name (cdr km)))
                              (and hook? (help-hook name))
                              (and (not c) (procedure? value) (help-procedure name value))
                              (and v (variable-bound? v) (not km) (not (procedure? value))
                                   (format "A variable. Its value:\n\n~a"
                                           (code-block (let ((s (format "~s" value)))
                                                         (if (> (string-length s) 2000)
                                                             (string-append (substring s 0 2000) " ...")
                                                             s)))))))))
    (and (pair? parts)
         (string-append (string-join parts "\n")
                        (if (or c (procedure? value)) (source-section name) "")))))

(define (describe-name name)
  "Show what NAME (a symbol) is on the *help* page."
  (let ((text (help-text name)))
    (if text
        (help-show! (symbol->string name) text)
        (message "Nothing is called ~a" name))))

(define (describable-names)
  ;; Candidates for everything with a description.
  (define (entry name kind doc)
    (candidate (string-append (symbol->string name) "  " (first-sentence doc)) name kind))
  (define (by-name l) (sort l (lambda (a b) (string<? (symbol->string (car a)) (symbol->string (car b))))))
  (append
   (map (lambda (c) (entry (command-name c) (or (shortest-key (command-name c)) "command") (command-doc c)))
        (all-commands))
   (map (lambda (o) (entry (opt-name o) "option" (opt-doc o))) (all-options))
   (map (lambda (k) (entry (car k) "keymap" "")) (by-name *keymaps*))
   (map (lambda (h) (entry (car h) "hook" (cadr h))) (by-name *hook-docs*))
   (map (lambda (p) (entry (car p) "procedure" (cdr p)))
        (by-name
         (filter values
                 (module-map (lambda (name var)
                               (let ((v (and (variable-bound? var) (variable-ref var))))
                                 (and (procedure? v) (not (find-command name))
                                      (let ((doc (procedure-documentation v)))
                                        (and doc (cons name doc))))))
                             (current-module)))))))

(define-command (describe)
  "Pick a command, option, keymap, hook or procedure by its name or by what
it does, and read what it is: its keys, its value, its source. The name at
the cursor comes first."
  (let* ((here (name-at-cursor))
         (items (describable-names))
         (first (if here (filter (lambda (c) (eq? (vector-ref c 1) here)) items) '()))
         (r (pick "Describe" 'mode 'orderless
                  'items (append first (remp (lambda (c) (memq c first)) items)))))
    (when r (describe-name r))))

(define (name-in line col)
  "The Scheme name in LINE around column COL, as a symbol, or #f."
  (define (part? c) (not (or (char-whitespace? c) (string-index "()[]'\"`,;|" c))))
  (let* ((n (string-length line))
         (col (min col n))
         (start (let back ((i col)) (if (and (> i 0) (part? (string-ref line (- i 1)))) (back (- i 1)) i)))
         (end (let on ((i col)) (if (and (< i n) (part? (string-ref line i))) (on (+ i 1)) i))))
    (and (< start end) (string->symbol (string-trim-right (substring line start end) #\.)))))

(define (name-at-cursor)
  (let* ((ctx (or (editor-context) '()))
         (line (assq 'line-text ctx))
         (at (assq 'cursor ctx)))
    (and line at (string? (cadr line)) (name-in (cadr line) (caddr at)))))

;;; ----- the page -----------------------------------------------------------

(define (known-name? name) (and name (help-text name) #t))

(define-command (help-follow)
  "Describe the name at the cursor, or the first one marked as code on this
line of the *help* page."
  (let* ((here (name-at-cursor))
         (line (assq 'line-text (or (editor-context) '())))
         (marked (and line (string-match "`([^`]+)`" (cadr line))))
         (name (cond ((known-name? here) here)
                     (marked (string->symbol (match:substring marked 1)))
                     (else here))))
    (if name (describe-name name) (message "No name here"))))

(define-command (help-go-back)
  "Go back to what the *help* page showed before."
  (if (null? help-back)
      (message "This is the first page")
      (let ((page (car help-back)))
        (set! help-back (cdr help-back))
        (help-draw! page))))

(define-command (recent-commands)
  "The commands you ran last, newest first, with how long each took: what
did I just press?"
  (help-show! "Recent commands"
    (string-append
     "| Command | Times | Took |\n|---|---|---|\n"
     (string-concatenate
      (map (lambda (e)
             (format "| `~a` | ~a | ~a |\n" (car e) (cadr e)
                     (if (caddr e) (format "~,1f ms" (caddr e)) "")))
           *recent-commands*)))))

(define-keymap help-map)
(bind-all! help-map
  "Enter" 'help-follow
  "Backspace" 'help-go-back)
(set-buffer-keymap! help-buffer 'help-map)

(bind-all! global-map
  "F1" 'describe-key
  "Shift+F1" 'describe
  "Ctrl+F1" 'describe-keys)
