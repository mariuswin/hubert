;;; keys.scm: the built-in commands and the default keymaps (CUA).
;;;
;;; Built-in commands are carried out in Rust. A key bound to one runs
;;; without waiting for the Scheme thread; rebinding the key to a Scheme
;;; command sends it through Scheme instead.

;;; ----- editing ------------------------------------------------------------

(define-builtin move-left "Move every cursor one character left.")
(define-builtin move-right "Move every cursor one character right.")
(define-builtin move-up "Move every cursor one line up.")
(define-builtin move-down "Move every cursor one line down.")
(define-builtin select-left "Extend every selection one character left.")
(define-builtin select-right "Extend every selection one character right.")
(define-builtin select-up "Extend every selection one line up.")
(define-builtin select-down "Extend every selection one line down.")
(define-builtin move-word-left "Move every cursor to the previous word start.")
(define-builtin move-word-right "Move every cursor to the next word end.")
(define-builtin select-word-left "Extend every selection to the previous word start.")
(define-builtin select-word-right "Extend every selection to the next word end.")
(define-builtin move-line-start "Move every cursor to the start of its line.")
(define-builtin move-line-end "Move every cursor to the end of its line.")
(define-builtin select-line-start "Extend every selection to the start of its line.")
(define-builtin select-line-end "Extend every selection to the end of its line.")
(define-builtin move-doc-start "Move the cursor to the start of the buffer.")
(define-builtin move-doc-end "Move the cursor to the end of the buffer.")
(define-builtin select-doc-start "Extend the selection to the start of the buffer.")
(define-builtin select-doc-end "Extend the selection to the end of the buffer.")
(define-builtin page-up "Move one screen up.")
(define-builtin page-down "Move one screen down.")
(define-builtin select-page-up "Extend the selection one screen up.")
(define-builtin select-page-down "Extend the selection one screen down.")
(define-builtin select-all "Select the whole buffer.")
(define-builtin delete-backward "Delete the character before every cursor, or the selections.")
(define-builtin delete-forward "Delete the character after every cursor, or the selections.")
(define-builtin newline "Insert a line break at every cursor.")
(define-builtin indent
  "Insert a tab at every cursor; with a selection over several lines, indent them.")
(define-builtin copy "Copy the selections to the clipboard.")
(define-builtin cut "Cut the selections to the clipboard.")
(define-builtin paste "Paste the clipboard at every cursor.")
(define-builtin undo "Undo the last change.")
(define-builtin redo "Redo the last undone change.")
(define-builtin fill-paragraph
  "Hard-wrap the paragraph around the cursor at the fill column.")
(define-builtin delete-word-backward "Delete the selections, or back to the previous word start.")
(define-builtin delete-word-forward "Delete the selections, or on to the next word end.")
(define-builtin delete-to-line-start
  "Delete the selections, or back to the start of the line (at the start: join with the line above).")
(define-builtin delete-to-line-end
  "Delete the selections, or on to the end of the line (at the end: join with the line below).")
(define-builtin delete-line "Delete every line a cursor or selection is on.")
(define-builtin open-line-below "Start a new line below the cursor's line.")
(define-builtin open-line-above "Start a new line above the cursor's line.")
(define-builtin outdent "Remove one level of indentation from the selected lines.")
(define-builtin move-lines-up "Move the selected lines up past the line above.")
(define-builtin move-lines-down "Move the selected lines down past the line below.")
(define-builtin duplicate-lines-up "Copy the selected lines; the cursor stays on the upper copy.")
(define-builtin duplicate-lines-down "Copy the selected lines; the cursor goes to the lower copy.")
(define-builtin select-line "Select the cursor's whole line; again, add the next line.")
(define-builtin collapse-selection "Drop extra cursors, then the selection.")
(define-builtin jump-back "Go back to where the cursor was before its last jump (a search, a definition, Ctrl+Home).")
(define-builtin jump-forward "Go forward again to where jump-back came from.")
(define-builtin flash-jump
  "Jump to a match on the screen: type a character or two, then the label of the match.")
(define-builtin flash-select
  "Like flash-jump, selecting from the cursor to the match.")
(define-builtin add-cursor-above "Add a cursor one row above the topmost cursor.")
(define-builtin add-cursor-below "Add a cursor one row below the lowest cursor.")
(define-builtin select-next-occurrence
  "Select the word at the cursor; with a selection, add the next occurrence of its text.")
(define-builtin select-all-occurrences
  "Select every occurrence of the selected text (or of the word at the cursor).")
(define-builtin split-lines "Split every selection into one selection per line.")
(define-builtin seek-right
  "Move to the next occurrence on the line of the character typed next (again: the same one).")
(define-builtin seek-left
  "Move to the previous occurrence on the line of the character typed next.")
(define-builtin select-seek-right
  "Extend the selection to the next occurrence on the line of the character typed next.")
(define-builtin select-seek-left
  "Extend the selection to the previous occurrence on the line of the character typed next.")
(define-builtin move-paragraph-up "Move to the start of this or the previous paragraph.")
(define-builtin move-paragraph-down "Move to the start of the next paragraph.")
(define-builtin select-paragraph-up "Extend the selection to the start of this or the previous paragraph.")
(define-builtin select-paragraph-down "Extend the selection to the start of the next paragraph.")

;;; ----- files and windows --------------------------------------------------

(define-builtin save "Save the current file (asks for a name if it has none).")
(define-builtin save-as "Save the current file under a new name.")
(define-builtin open-dialog "Open a file with the system file dialog.")
(define-builtin close-buffer "Close the current buffer.")
(define-builtin quit "Close this window (asks about its unsaved changes); Hubert ends with its last window.")
(define-builtin toggle-wrap "Turn soft wrap on or off.")

;;; ----- pickers ------------------------------------------------------------

(define-builtin picker-next "Select the next entry (wraps around).")
(define-builtin picker-previous "Select the previous entry (wraps around).")
(define-builtin picker-page-down "Move the selection one page down.")
(define-builtin picker-page-up "Move the selection one page up.")
(define-builtin picker-accept "Take the selected entry.")
(define-builtin picker-accept-input "Take the typed text as it is (pickers that allow it).")
(define-builtin picker-cancel "Close the picker and go back to where you were.")
(define-builtin picker-toggle-fuzzy "Switch between orderless and fzf matching.")
(define-builtin picker-preview "Open the selected entry without closing the picker.")

;;; ----- the CUA keymap -----------------------------------------------------

(define-keymap cua-map)
(bind-all! cua-map
  "ArrowLeft" 'move-left           "ArrowRight" 'move-right
  "ArrowUp" 'move-up               "ArrowDown" 'move-down
  "Shift+ArrowLeft" 'select-left   "Shift+ArrowRight" 'select-right
  "Shift+ArrowUp" 'select-up       "Shift+ArrowDown" 'select-down
  "Ctrl+ArrowLeft" 'move-word-left "Ctrl+ArrowRight" 'move-word-right
  "Ctrl+Shift+ArrowLeft" 'select-word-left
  "Ctrl+Shift+ArrowRight" 'select-word-right
  ;; The grammar: an arrow moves, Shift selects on the way, Ctrl takes a
  ;; bigger unit (word, paragraph), Alt moves lines, Ctrl+Alt is about
  ;; cursors (seek a character, add a cursor).
  "Ctrl+ArrowUp" 'move-paragraph-up "Ctrl+ArrowDown" 'move-paragraph-down
  "Ctrl+Shift+ArrowUp" 'select-paragraph-up
  "Ctrl+Shift+ArrowDown" 'select-paragraph-down
  "Ctrl+Alt+ArrowRight" 'seek-right "Ctrl+Alt+ArrowLeft" 'seek-left
  "Ctrl+Alt+Shift+ArrowRight" 'select-seek-right
  "Ctrl+Alt+Shift+ArrowLeft" 'select-seek-left
  "Ctrl+Alt+ArrowUp" 'add-cursor-above "Ctrl+Alt+ArrowDown" 'add-cursor-below
  "Alt+ArrowLeft" 'jump-back "Alt+ArrowRight" 'jump-forward
  "F2" 'flash-jump "Shift+F2" 'flash-select
  "Ctrl+KeyD" 'select-next-occurrence "Ctrl+Shift+KeyD" 'select-all-occurrences
  "Ctrl+Shift+KeyL" 'split-lines
  "Home" 'move-line-start          "End" 'move-line-end
  "Shift+Home" 'select-line-start  "Shift+End" 'select-line-end
  "Ctrl+Home" 'move-doc-start      "Ctrl+End" 'move-doc-end
  "Ctrl+Shift+Home" 'select-doc-start
  "Ctrl+Shift+End" 'select-doc-end
  "PageUp" 'page-up                "PageDown" 'page-down
  "Shift+PageUp" 'select-page-up   "Shift+PageDown" 'select-page-down
  "Ctrl+KeyA" 'select-all
  "Backspace" 'delete-backward     "Shift+Backspace" 'delete-backward
  "Delete" 'delete-forward
  "Ctrl+Backspace" 'delete-word-backward
  "Ctrl+Delete" 'delete-word-forward
  "Ctrl+Shift+Backspace" 'delete-to-line-start
  "Ctrl+Shift+Delete" 'delete-to-line-end
  "Ctrl+Shift+KeyK" 'delete-line
  "Enter" 'newline                 "Shift+Enter" 'newline
  "Ctrl+Enter" 'open-line-below    "Ctrl+Shift+Enter" 'open-line-above
  "Tab" 'indent                    "Shift+Tab" 'outdent
  "Alt+ArrowUp" 'move-lines-up     "Alt+ArrowDown" 'move-lines-down
  "Alt+Shift+ArrowUp" 'duplicate-lines-up
  "Alt+Shift+ArrowDown" 'duplicate-lines-down
  "Ctrl+KeyL" 'select-line
  "Escape" 'collapse-selection
  "Ctrl+KeyC" 'copy                "Ctrl+Insert" 'copy
  "Ctrl+KeyX" 'cut                 "Shift+Delete" 'cut
  "Ctrl+KeyV" 'paste               "Shift+Insert" 'paste
  "Ctrl+KeyZ" 'undo
  "Ctrl+Shift+KeyZ" 'redo          "Ctrl+KeyY" 'redo
  "Alt+KeyQ" 'fill-paragraph)

;;; ----- the global keymap --------------------------------------------------

;; Active everywhere, below the keymaps of the focused part.
(define-keymap global-map)
(bind-all! global-map
  "Ctrl+KeyS" 'save
  "Ctrl+Shift+KeyS" 'save-as
  "Ctrl+KeyQ" 'quit
  "Ctrl+KeyW" 'close-buffer
  ;; Zoom, by the character the key types (so + and - work on any
  ;; layout and on the numpad).
  "Ctrl++" 'zoom-in                "Ctrl+=" 'zoom-in
  "Ctrl+-" 'zoom-out               "Ctrl+0" 'zoom-reset)

;; An editable page (edit-page!): its own keys while you edit it.
(define-keymap page-edit-map)
(bind-all! page-edit-map
  "Ctrl+KeyS" 'page-edit-apply
  "Ctrl+Enter" 'page-edit-apply
  "Escape" 'page-edit-escape)

(define-keymap picker-map)
(bind-all! picker-map
  "ArrowDown" 'picker-next         "Ctrl+KeyN" 'picker-next
  "ArrowUp" 'picker-previous       "Ctrl+KeyP" 'picker-previous
  "PageDown" 'picker-page-down     "PageUp" 'picker-page-up
  ;; Tab as in Gliver's palette and page's prompts.
  "Tab" 'picker-next                "Shift+Tab" 'picker-previous
  "Alt+ArrowDown" 'picker-next      "Alt+ArrowUp" 'picker-previous
  "Alt+Shift+ArrowDown" 'picker-next
  "Alt+Shift+ArrowUp" 'picker-previous
  "Enter" 'picker-accept           "Shift+Enter" 'picker-accept
  ;; The input is one line: these would add line breaks to it.
  "Ctrl+Enter" 'picker-accept      "Ctrl+Shift+Enter" 'picker-accept
  "Escape" 'picker-cancel          "Ctrl+KeyG" 'picker-cancel
  "Alt+Enter" 'picker-accept-input
  "Alt+KeyZ" 'picker-toggle-fuzzy
  "Alt+Period" 'picker-preview)

(set-keymap-stack! 'text '(cua-map global-map))
(set-keymap-stack! 'picker '(picker-map cua-map global-map))
