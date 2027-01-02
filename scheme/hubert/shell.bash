# What the Bash of a shell page reads instead of ~/.bashrc (see shell.scm).
#
# Hubert gives it commands on descriptor 9 and tells it to read one by a line
# on the terminal. Bash answers with messages (__hubert_say) that the page does
# not show: start, prompt (exit status and folder), ready, complete.

[ -r ~/.bashrc ] && . ~/.bashrc

__hubert_token=$HUBERT_SHELL_TOKEN
unset HUBERT_SHELL_TOKEN
# The page keeps the history.
unset HISTFILE
set +o history

# What the option shell-variables sets.
IFS= read -r -d '' -u 9 __hubert_vars && eval "$__hubert_vars"

__hubert_status=0 __hubert_ran='' __hubert_quiet=''

__hubert_say() { printf '\e]7133;%s;%s;%s\a' "$__hubert_token" "$1" "$2"; }

# Runs just before a command, which sees the exit status of the last one.
__hubert_start() {
  __hubert_ran=1
  __hubert_say start
  return "$__hubert_status"
}

__hubert_now() { __hubert_now=$?; }

__hubert_prompt() {
  local note=''
  PS1=''
  if [ -z "$__hubert_quiet" ]; then
    [ -n "$__hubert_ran" ] || __hubert_now=0
    __hubert_status=$__hubert_now
    __hubert_say prompt "$__hubert_now;$PWD"
    case $__hubert_now in
      0 | 130) ;; # 130: Ctrl+C, which shows itself
      12[89] | 1[3-9]?) note=$(kill -l "$__hubert_now" 2>/dev/null) && note="ended by $note" || note="exit $__hubert_now" ;;
      *) note="exit $__hubert_now" ;;
    esac
    [ -z "$note" ] || printf '\e[2m[%s]\e[0m\n' "$note"
    PS1=${HUBERT_PS1-'\[\e[34m\]\w\[\e[0m\] \$ '}
  fi
  __hubert_ran='' __hubert_quiet=''
  PS1+='\[\e]7133;'$__hubert_token';ready\a\]'
}

# First and last, around what ~/.bashrc has there (zoxide, direnv).
PROMPT_COMMAND=(__hubert_now ${PROMPT_COMMAND[0]:+"${PROMPT_COMMAND[@]}"} __hubert_prompt)
PS2=''

# Completes the last word of a command: reads the command's text and its words
# (their number first), and says what the last could be. A name that is a
# file's is marked with a leading /, so that Hubert quotes it.
__hubert_complete() {
  __hubert_quiet=1
  local n i word command spec='' run='' files='' nospace='' reply=() COMPREPLY=()
  local COMP_LINE COMP_POINT COMP_WORDS=() COMP_CWORD COMP_TYPE=9 COMP_KEY=9
  IFS= read -r -d '' -u 9 COMP_LINE
  IFS= read -r -d '' -u 9 n
  for ((i = 0; i < n; i++)); do IFS= read -r -d '' -u 9 'COMP_WORDS[i]'; done
  COMP_POINT=${#COMP_LINE} COMP_CWORD=$((n - 1)) word=${COMP_WORDS[n - 1]} command=${COMP_WORDS[0]}
  if ((n == 1)) && [[ $word != */* ]]; then
    mapfile -t reply < <(compgen -c -- "$word" | sort -u | head -n 3000)
  elif [[ $word == \$* && $word != */* ]]; then
    mapfile -t reply < <(compgen -v -P '$' -- "${word#?}")
    nospace=1
  elif ((n > 1)) && [ -n "$command" ]; then
    # Completion functions set options with compopt, which works only inside
    # Bash's own completion.
    compopt() {
      # bash-completion's _filedir calls us with a newline IFS. Join "$*" with spaces.
      local IFS=' '
      [[ " $* " != *' -o filenames '* ]] || files=1
      [[ " $* " != *' -o nospace '* ]] || nospace=1
    }
    for i in 1 2; do
      spec=$(complete -p -- "$command" 2>/dev/null) || spec=$(complete -p -- "${command##*/}" 2>/dev/null) ||
        spec=$(complete -p -D 2>/dev/null) || break
      [[ $spec != *' -o filenames '* ]] || files=1
      [[ $spec != *' -o nospace '* ]] || nospace=1
      if [[ $spec =~ ' -F '([^ ]+) ]]; then
        "${BASH_REMATCH[1]}" "$command" "$word" "${COMP_WORDS[n - 2]}" </dev/null 2>/dev/null
        # 124: it loaded the command's own completion; ask again.
        [ $? = 124 ] && continue
        reply=("${COMPREPLY[@]}")
      else
        spec=${spec#complete }
        mapfile -t reply < <(eval "compgen ${spec% *} -- \"\$word\"" 2>/dev/null)
      fi
      break
    done
    unset -f compopt
  fi
  if [ ${#reply[@]} = 0 ]; then
    files=1
    case $command in
      cd | rmdir | pushd) mapfile -t reply < <(compgen -d -- "$word") ;;
      *) mapfile -t reply < <(compgen -f -- "$word") ;;
    esac
  fi
  for i in "${!reply[@]}"; do
    word=${reply[i]}
    if [ -n "$files" ]; then
      [[ $word != '~/'* ]] || word=$HOME${word#'~'}
      [[ ! -d $word || $word == */ ]] || reply[i]+=/
      reply[i]=/${reply[i]}
    else
      reply[i]=" ${reply[i]}"
    fi
  done
  local IFS=$'\x1f'
  __hubert_say complete "${nospace:-0};${reply[*]}"
}
