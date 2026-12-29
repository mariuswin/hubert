;;; markup.scm -- rendered markup: Markdown and Org as they read, not as
;;; they are typed.
;;;
;;; With the render-markup option on for a file type, emphasis markers,
;;; heading marks and link targets are hidden, list bullets show as "•",
;;; formulas render with Typst and pictures show below their line. The
;;; line with the cursor shows its source.
;;;
;;; A rule is a regular expression (Rust syntax) with one action per
;;; capture group:
;;;   hide                    the group is not shown
;;;   "text"                  the group shows as this text
;;;   (face "markup.bold")    the group gets this face
;;;   math, display-math      the group is a Typst formula; the whole match
;;;                           shows it (display-math: on a line of its own)
;;;   latex, display-latex    the same for LaTeX (converted by mitex)
;;;   image                   the group is a picture path; the match is
;;;                           hidden and the picture shows below the line
;;;   #f                      nothing
;;; Rules are tried in order; a match overlapping an earlier one is
;;; dropped. An 'opaque rule protects its whole match (nothing inside
;;; code or a formula is touched). Code blocks are always left alone.
;;; Formulas with a backslash count as LaTeX.

(define (markup-rule regex actions . flags)
  "A rendered-markup rule: REGEX, one action per capture group, and the
flag 'opaque. See markup.scm for the actions."
  (list regex (and (memq 'opaque flags) #t) actions))

(define *markup-rules* (make-eq-hashtable))

(define (set-markup-rules! syntax rules)
  "Use RULES for SYNTAX ('markdown or 'org)."
  (hashtable-set! *markup-rules* syntax rules)
  (%request (list 'markup-rules (symbol->string syntax) rules)))

(define (markup-rules syntax)
  "The rendered-markup rules of SYNTAX."
  (hashtable-ref *markup-rules* syntax '()))

(define (add-markup-rule! syntax rule)
  "Try RULE before the other rules of SYNTAX."
  (set-markup-rules! syntax (cons rule (markup-rules syntax))))

;; Formulas, the same in both syntaxes: $$…$$ and \[…\] on a line of their
;; own are displayed, $…$ and \(…\) sit in the line.
(define formula-rules
  (list
   (markup-rule "\\$\\$(.+?)\\$\\$" '(display-math) 'opaque)
   (markup-rule "\\\\\\[(.+?)\\\\\\]" '(display-latex) 'opaque)
   (markup-rule "\\\\\\((.+?)\\\\\\)" '(latex) 'opaque)
   (markup-rule "\\$([^\\s$](?:[^$]*[^\\s$])?)\\$" '(math) 'opaque)))

(define markdown-markup
  (append
   (list
    ;; Code spans: the backticks go, nothing inside is touched.
    (markup-rule "(`+)[^`]+?(`+)" '(hide hide) 'opaque))
   formula-rules
   (list
    (markup-rule "!\\[[^\\]]*\\]\\(([^)\\s]+)(?:\\s+\"[^\"]*\")?\\)" '(image) 'opaque)
    ;; HTML pictures, as READMEs write them: <img src="…" width="120">
    ;; shows the picture (at that width); the <picture> and <source> around
    ;; it go.
    (markup-rule "<img\\s[^>]*?src=\"([^\"]+)\"[^>]*>" '(image) 'opaque)
    (markup-rule "(</?picture>|<source\\s[^>]*>)" '(hide) 'opaque)
    ;; Links keep their text.
    (markup-rule "(\\[)[^\\]]+(\\]\\([^)]*\\))" '(hide hide))
    (markup-rule "(<)(?:https?|mailto):[^>\\s]+(>)" '(hide hide))
    (markup-rule "(\\*\\*|__)([^*\\s](?:[^*]*?[^*\\s])?)(\\*\\*|__)" '(hide (face "markup.bold") hide))
    (markup-rule "(\\*)([^*\\s](?:[^*]*?[^*\\s])?)(\\*)" '(hide (face "markup.italic") hide))
    (markup-rule "(?:^|[^\\w])(_)([^_\\s](?:[^_]*?[^_\\s])?)(_)(?:[^\\w]|$)" '(hide (face "markup.italic") hide))
    (markup-rule "(~~)([^~]+)(~~)" '(hide (face "markup.strikethrough") hide))
    (markup-rule "^(#{1,6}\\s+)" '(hide))
    (markup-rule "^\\s*[-*+]\\s+(\\[ \\])\\s" '("☐"))
    (markup-rule "^\\s*[-*+]\\s+(\\[[xX]\\])\\s" '("☑"))
    (markup-rule "^\\s*([-*+])\\s" '("•")))))

;; Org emphasis needs a border: a space, a bracket or the line's end.
(define (org-emphasis marker face)
  (let ((m (string-append "\\" marker)))
    (markup-rule (string-append "(?:^|[\\s(\"'])(" m ")([^" m "\\s](?:[^" m "]*?[^" m "\\s])?)(" m
                                ")(?:$|[\\s.,;:!?)\"'-])")
                 (list 'hide (list 'face face) 'hide))))

(define org-markup
  (append
   (list
    (markup-rule "(?:^|[\\s(])(=)([^=\\s](?:[^=]*?[^=\\s])?)(=)(?:$|[\\s.,;:!?)])"
                 '(hide (face "markup.raw") hide) 'opaque)
    (markup-rule "(?:^|[\\s(])(~)([^~\\s](?:[^~]*?[^~\\s])?)(~)(?:$|[\\s.,;:!?)])"
                 '(hide (face "markup.raw") hide) 'opaque))
   formula-rules
   (list
    (markup-rule "\\[\\[(?:file:)?([^\\]]+\\.(?i:png|jpe?g|gif|webp|svg))\\]\\]" '(image) 'opaque)
    (markup-rule "(\\[\\[[^\\]]+\\]\\[)[^\\]]+(\\]\\])" '(hide hide))
    (markup-rule "(\\[\\[)[^\\]]+(\\]\\])" '(hide hide))
    (org-emphasis "*" "markup.bold")
    (org-emphasis "/" "markup.italic")
    (org-emphasis "+" "markup.strikethrough")
    (markup-rule "^(#\\+(?i:title):\\s*)(.*)" '(hide (face "markup.heading.1")))
    (markup-rule "^(\\*+\\s+)" '(hide))
    (markup-rule "^\\s*[-+]\\s+(\\[ \\])\\s" '("☐"))
    (markup-rule "^\\s*[-+]\\s+(\\[[xX]\\])\\s" '("☑"))
    (markup-rule "^\\s*([-+])\\s" '("•")))))

(set-markup-rules! 'markdown markdown-markup)
(set-markup-rules! 'org org-markup)

(define-option render-markup '()
  "File extensions where markup is rendered: emphasis markers, heading
marks and link targets hidden, bullets drawn, formulas and pictures shown.
The cursor's line shows its source. E.g. '(\"md\" \"org\").")

(add-hook! 'option-changed
  (lambda (name value)
    (when (eq? name 'render-markup)
      (unless (and (list? value) (for-all string? value))
        (error 'render-markup "expected a list of file extensions" value))
      (%request (list 'render-markup value)))))

(define-command (toggle-render-markup)
  "Show Markdown and Org files rendered (hidden markup, formulas,
pictures) or as plain source."
  (set-option! 'render-markup
               (if (null? (option 'render-markup)) '("md" "markdown" "org") '()))
  (message "Rendered markup: ~a" (if (null? (option 'render-markup)) "off" "on")))

(define-command (reload-pictures)
  "Load the pictures (and formulas) shown in the text again, after they
changed on disk."
  (%request '(reload-objects)))
