use std::collections::HashMap;
use std::path::{Path, PathBuf};

use portable_pty::CommandBuilder;

const ZSH_INTEGRATION: &str = r#"
# --- metroterm shell integration (zsh) ---
if [[ -o interactive ]] && [[ -z "$METROTERM_SHELL_INTEGRATION" ]]; then
  export METROTERM_SHELL_INTEGRATION=1

  # Tell the app where this shell keeps its history. $HISTFILE is set by the
  # rc file just run and is never exported, so the history menu, which reads
  # the file directly, would otherwise only know the default ~/.zsh_history.
  # One line per distinct path, written once.
  if [[ -n "$HISTFILE" && "$HISTFILE" == /* && -n "$METROTERM_CONFIG_DIR" ]]; then
    __metroterm_hf_list="$METROTERM_CONFIG_DIR/shell-histfiles"
    __metroterm_hf_known=
    [[ -r "$__metroterm_hf_list" ]] && __metroterm_hf_known="$(<"$__metroterm_hf_list")"
    if [[ $'\n'"$__metroterm_hf_known"$'\n' != *$'\n'"$HISTFILE"$'\n'* ]]; then
      builtin printf '%s\n' "$HISTFILE" >> "$__metroterm_hf_list" 2>/dev/null
    fi
    unset __metroterm_hf_list __metroterm_hf_known
  fi

  # Per-pane history, when the app asked for it. This runs after the user's
  # .zshrc, which is the only reason it can work at all: $HISTFILE is theirs to
  # set, wherever they like, and nothing outside this shell knew where it
  # points until now. Seed once from there so the pane does not start blank,
  # write down how much was seeded — everything past that mark is what this
  # pane adds, and is what goes home when it closes — and only then repoint.
  # zsh loads the history file after .zshrc, so the switch lands before the
  # first line is read.
  if [[ -n "$METROTERM_HISTFILE" ]]; then
    if [[ ! -e "$METROTERM_HISTFILE" ]]; then
      # The origin is recorded even when there is nothing to copy from it yet:
      # a first-ever shell has no history file, and it is exactly that user
      # whose commands would otherwise have nowhere to go when the pane closes.
      if [[ -n "$HISTFILE" ]]; then
        builtin printf '%s\n' "$HISTFILE" > "$METROTERM_HISTFILE.origin" 2>/dev/null
        if [[ -r "$HISTFILE" ]]; then
          command tail -n 5000 "$HISTFILE" > "$METROTERM_HISTFILE" 2>/dev/null
        fi
      fi
      [[ -e "$METROTERM_HISTFILE" ]] || : > "$METROTERM_HISTFILE" 2>/dev/null
      command wc -c < "$METROTERM_HISTFILE" 2>/dev/null | command tr -d ' \n' \
        > "$METROTERM_HISTFILE.seed" 2>/dev/null
    fi
    HISTFILE="$METROTERM_HISTFILE"
    # The exit rewrite keeps at most SAVEHIST entries, from a memory capped at
    # HISTSIZE. Smaller than the seed, that rewrite leaves the pane's file
    # shorter than its own seed mark — which the merge on close reads as "the
    # file was replaced under us" and rightly refuses, losing this pane's
    # commands. The caps only govern the pane's private file now, so raising
    # them costs nothing. Left at zero: a user who saves no history has asked
    # for exactly that.
    if (( SAVEHIST > 0 )); then
      (( SAVEHIST < 100000 )) && SAVEHIST=100000
      (( HISTSIZE < SAVEHIST )) && HISTSIZE=$SAVEHIST
    fi
  fi

  __metroterm_osc() { builtin printf '\e]%s\a' "$1"; }

  # Vi mode links the `main` keymap to `viins` (`bindkey -A viins main`);
  # emacs mode links it to `emacs`. The link survives plugins like
  # zsh-vi-mode that rebind `^[` to their own widgets, so it beats sniffing
  # the Esc widget name.
  __metroterm_report_edit_mode() {
    if [[ "$(builtin bindkey -lL main)" == *viins* ]]; then
      __metroterm_osc "133;V;1"
    else
      __metroterm_osc "133;V;0"
    fi
  }

  # OSC 7: report the working directory so the app tracks it precisely (used for
  # opening new tabs / splits in the same place). The daemon percent-DECODES the
  # payload (OSC 7 carries a file: URI), so a literal `%` in the path must be
  # escaped as %25 or a dir like `/tmp/a%20b` would decode to `/tmp/a b`.
  __metroterm_report_cwd() { builtin printf '\e]7;file://%s%s\a' "${HOST:-localhost}" "${PWD//\%/%25}"; }

  # D (command finished + its exit code) gets its own hook, *prepended* to
  # precmd_functions rather than bundled into __metroterm_precmd below: the app only
  # switches back to prompt-editing when D arrives, so every hook that runs
  # before it is a window where keystrokes go raw to the PTY, get kernel-echoed
  # into the grid, and bait zsh's PROMPT_SP into leaving a stray `char + %` line.
  # The user's precmd chain (git-status prompts, conda, …) can take hundreds of
  # ms — D must not wait for it.
  __metroterm_precmd_d() {
    local ret=$?
    if [[ -n "$__metroterm_cmd_active" ]]; then
      __metroterm_osc "133;D;$ret"
      unset __metroterm_cmd_active
    fi
  }

  # The rest of the prompt bookkeeping runs right before the prompt is drawn,
  # *after* the user's hooks: report cwd, then open a fresh prompt (A).
  __metroterm_precmd() {
    __metroterm_report_cwd
    __metroterm_report_edit_mode
    __metroterm_osc "133;A"
    # Prompt-end marker (B): emitted at the very end of the prompt — exactly where
    # input begins — by living in PS1 (wrapped in %{...%} so zsh excludes it from
    # prompt width). We (re)append it here in precmd rather than once at load,
    # because prompt frameworks (powerlevel10k / starship / oh-my-zsh) rebuild
    # PS1 in their own precmd and would otherwise drop it. This precmd runs last
    # (added after the user's), and the sentinel check keeps a static PS1 from
    # accumulating duplicate markers.
    [[ "$PS1" != *$'\e]133;B\a'* ]] && PS1="$PS1"$'%{\e]133;B\a%}'
  }

  # preexec runs after the user hits Enter, before the command runs: mark the
  # start of command output (C). We track an "active" flag so the very first
  # prompt (no command yet) doesn't emit a bogus D. The C mark carries the
  # submitted line ($1), truncated (detection only reads the front) and with
  # the bytes that would break OSC framing or the daemon's percent-decode
  # escaped (% ESC BEL CR NL) — the coding-agent detection input on Windows,
  # where ConPTY has no process table to poll (see core::cli_agent).
  __metroterm_preexec() {
    __metroterm_cmd_active=1
    local cmd=$1
    cmd=${cmd[1,512]}
    cmd=${cmd//\%/%25}
    cmd=${cmd//$'\e'/%1B}
    cmd=${cmd//$'\a'/%07}
    cmd=${cmd//$'\r'/%0D}
    cmd=${cmd//$'\n'/%0A}
    __metroterm_osc "133;C;$cmd"
  }

  autoload -Uz add-zsh-hook
  add-zsh-hook precmd __metroterm_precmd
  add-zsh-hook preexec __metroterm_preexec
  # add-zsh-hook can only append, and the user's hooks are all registered by now
  # (their .zshrc ran before this file) — prepend the D emitter by hand so it's
  # the first thing to run when a command exits. Users who define a classic
  # `precmd()` function still get ahead of us (zsh calls it before the array);
  # that's out of reach without wrapping their function.
  precmd_functions=(__metroterm_precmd_d $precmd_functions)

  # Startup kept ZDOTDIR aimed at our throwaway redirector dir so zsh read every
  # one of our startup files. Now they've all run, point it back at the user's
  # real config dir for the live session: tools that resolve state via
  # ${ZDOTDIR:-$HOME} *at runtime* (compinit's .zcompdump, lazily-compiled plugin
  # caches) — and a nested plain `zsh` — must land in the user's dir, not our
  # empty temp one. One-shot: fires on the first precmd, then removes itself.
  __metroterm_restore_zdotdir() {
    ZDOTDIR=${METROTERM_USER_ZDOTDIR:-$HOME}
    add-zsh-hook -d precmd __metroterm_restore_zdotdir
    unfunction __metroterm_restore_zdotdir
  }
  add-zsh-hook precmd __metroterm_restore_zdotdir
fi
# --- end metroterm shell integration ---
"#;

const FISH_INTEGRATION: &str = r#"
# --- metroterm shell integration (fish) ---
# Guard on *emptiness* (`test -z`), not definedness (`set -q`): `setup()` resets the
# sentinel to an empty-but-exported "" at each spawn boundary, and fish reports an
# empty exported var as *set*, so `not set -q` would skip the install on every fish
# launch (OSC 133 never arms). `-z` matches the zsh/bash guards and the empty reset —
# it installs once for a fresh top-level shell while an inherited `1` still blocks it.
if status is-interactive; and test -z "$METROTERM_SHELL_INTEGRATION"
  set -gx METROTERM_SHELL_INTEGRATION 1

  function __metroterm_osc
    printf '\e]%s\a' $argv[1]
  end

  function __metroterm_report_edit_mode
    switch $fish_key_bindings
      case '*vi*'
        __metroterm_osc "133;V;1"
      case '*'
        __metroterm_osc "133;V;0"
    end
  end

  # The daemon percent-decodes the OSC 7 payload; escape literal `%` as %25 so
  # a path like /tmp/a%20b round-trips instead of decoding to /tmp/a b.
  function __metroterm_report_cwd
    printf '\e]7;file://%s%s\a' (hostname) (string replace --all '%' '%25' -- $PWD)
  end

  # The C mark carries the submitted line, truncated and with the bytes that
  # would break OSC framing or the daemon's percent-decode escaped (% ESC BEL
  # CR NL) — the Windows agent-detection input (see core::cli_agent). fish
  # command substitution splits output on newlines, so a multi-line command
  # arrives as a list; the final `string join` re-joins it with the escaped
  # newline. `%` must be escaped first (the other escapes introduce `%`).
  function __metroterm_preexec --on-event fish_preexec
    set -g __metroterm_cmd_active 1
    set -l cmd (string sub -l 512 -- $argv[1] | string replace -a '%' '%25' | string replace -a \e '%1B' | string replace -a \a '%07' | string replace -a \r '%0D' | string join '%0A')
    __metroterm_osc "133;C;$cmd"
  end

  # Runs on the fish_prompt *event*, which fires before fish calls the
  # fish_prompt *function* to render the prompt text — i.e. exactly where A
  # (prompt start) belongs.
  function __metroterm_precmd --on-event fish_prompt
    set -l ret $status
    if set -q __metroterm_cmd_active
      __metroterm_osc "133;D;$ret"
      set -e __metroterm_cmd_active
    end
    __metroterm_report_cwd
    __metroterm_report_edit_mode
    __metroterm_osc "133;A"
  end

  functions -c fish_prompt __metroterm_original_fish_prompt
  function fish_prompt
    __metroterm_original_fish_prompt
    __metroterm_osc "133;B"
  end
end
# --- end metroterm shell integration ---
"#;

const BASH_INTEGRATION: &str = r#"
# --- metroterm shell integration (bash) ---
if [[ $- == *i* ]] && [[ -z "$METROTERM_SHELL_INTEGRATION" ]]; then
  export METROTERM_SHELL_INTEGRATION=1

  # Tell the app where this shell keeps its history. $HISTFILE is set by the
  # rc file just run and is never exported, so the history menu, which reads
  # the file directly, would otherwise only know the default ~/.bash_history.
  # One line per distinct path, written once.
  if [[ -n "$HISTFILE" && "$HISTFILE" == /* && -n "$METROTERM_CONFIG_DIR" ]]; then
    __metroterm_hf_list="$METROTERM_CONFIG_DIR/shell-histfiles"
    __metroterm_hf_known=
    [[ -r "$__metroterm_hf_list" ]] && __metroterm_hf_known="$(<"$__metroterm_hf_list")"
    if [[ $'\n'"$__metroterm_hf_known"$'\n' != *$'\n'"$HISTFILE"$'\n'* ]]; then
      builtin printf '%s\n' "$HISTFILE" >> "$__metroterm_hf_list" 2>/dev/null
    fi
    unset __metroterm_hf_list __metroterm_hf_known
  fi

  # Per-pane history — see the zsh block for why this can only be done here,
  # after the user's rc has decided where their history lives. bash loads the
  # file after the startup files too, so repointing here still precedes the
  # load.
  if [[ -n "$METROTERM_HISTFILE" ]]; then
    if [[ ! -e "$METROTERM_HISTFILE" ]]; then
      # The origin is recorded even when there is nothing to copy from it yet:
      # a first-ever shell has no history file, and it is exactly that user
      # whose commands would otherwise have nowhere to go when the pane closes.
      if [[ -n "$HISTFILE" ]]; then
        builtin printf '%s\n' "$HISTFILE" > "$METROTERM_HISTFILE.origin" 2>/dev/null
        if [[ -r "$HISTFILE" ]]; then
          command tail -n 5000 "$HISTFILE" > "$METROTERM_HISTFILE" 2>/dev/null
        fi
      fi
      [[ -e "$METROTERM_HISTFILE" ]] || : > "$METROTERM_HISTFILE" 2>/dev/null
      command wc -c < "$METROTERM_HISTFILE" 2>/dev/null | command tr -d ' \n' \
        > "$METROTERM_HISTFILE.seed" 2>/dev/null
    fi
    HISTFILE="$METROTERM_HISTFILE"
    # On exit bash rewrites the file from a memory capped at HISTSIZE, then
    # truncates it to HISTFILESIZE lines — both default to 500, which is
    # smaller than the seed. The result would be a file shorter than its own
    # seed mark, which the merge on close reads as "replaced under us" and
    # rightly refuses, losing this pane's commands. Both caps only govern the
    # pane's private file now, so raising them costs nothing. Negative means
    # unlimited and is already enough.
    if (( ${HISTSIZE:-500} >= 0 && ${HISTSIZE:-500} < 100000 )) 2>/dev/null; then
      HISTSIZE=100000
    fi
    if (( ${HISTFILESIZE:-500} >= 0 && ${HISTFILESIZE:-500} < 100000 )) 2>/dev/null; then
      HISTFILESIZE=100000
    fi
  fi

  __metroterm_osc() { builtin printf '\e]%s\a' "$1"; }
  # `bind -v` reports readline's actual editing mode; `[[ -o vi ]]` misses
  # vi mode configured only in ~/.inputrc (`set editing-mode vi` flips
  # readline without setting the shell option).
  __metroterm_report_edit_mode() {
    if [[ "$(builtin bind -v 2>/dev/null)" == *"set editing-mode vi"* ]]; then
      __metroterm_osc "133;V;1"
    else
      __metroterm_osc "133;V;0"
    fi
  }
  # Escape literal `%` as %25 — the daemon percent-decodes the OSC 7 payload.
  #
  # Under Git Bash (msys) `$PWD` is an msys path — `/c/Users/x`, and `/tmp` for
  # mounts with no drive at all. The daemon runs Windows-side, where `/c/Users/x`
  # is not absolute but *drive-relative*, so it resolves to a bogus `C:\c\Users\x`
  # (see `pane::strip_uri_drive_slash`, which only un-prefixes `/C:/…`). `pwd -W`
  # is msys's own translation to the real Windows path, and it resolves mounts
  # that have a real backing directory (`/tmp` -> `C:/Users/x/AppData/Local/Temp`).
  # It has no leading slash, so add one to make it the absolute-path shape a
  # file: URI expects.
  #
  # For msys-only virtual mounts (`/proc`, `/dev`) there *is* no Windows path
  # and `pwd -W` is the identity, so require a drive letter and stay silent
  # otherwise — a `/proc` payload would land as drive-relative `C:\proc` and
  # fail the next spawn, whereas reporting nothing leaves the daemon holding
  # the last usable cwd. Testing the shape beats testing for a leading slash,
  # which cannot tell a translated path from an untranslated one.
  #
  # The branch is resolved once at install time; the `$(…)` inside still forks
  # per prompt (~6.8 ms under msys, vs ~0.3 ms for the plain `$PWD` path), which
  # is the price of a correct path and only paid by Git Bash panes.
  if [[ "$OSTYPE" == msys* || "$OSTYPE" == cygwin* ]]; then
    __metroterm_report_cwd() {
      local d
      d="$(builtin pwd -W 2>/dev/null)" || return 0
      [[ "$d" == ?:* ]] || return 0
      builtin printf '\e]7;file://%s/%s\a' "${HOSTNAME:-localhost}" "${d//\%/%25}"
    }
  else
    __metroterm_report_cwd() { builtin printf '\e]7;file://%s%s\a' "${HOSTNAME:-localhost}" "${PWD//\%/%25}"; }
  fi

  # Own hook for D, prepended to precmd_functions (same rationale as the zsh
  # path): the app flips back to prompt-editing on D, so it must fire the
  # instant the command exits, not after the user's precmd functions.
  __metroterm_precmd_d() {
    local ret=$?
    if [[ -n "$__metroterm_cmd_active" ]]; then
      __metroterm_osc "133;D;$ret"
      unset __metroterm_cmd_active
    fi
    return $ret
  }

  __metroterm_precmd() {
    local ret=$?
    __metroterm_report_cwd
    __metroterm_report_edit_mode
    __metroterm_osc "133;A"
    return $ret
  }

  # Prompt-end marker (B), wrapped in \[...\] so readline excludes it from the
  # prompt's on-screen width. It must be appended *after* every user
  # PROMPT_COMMAND entry: prompt frameworks (oh-my-bash, starship, …) rebuild
  # PS1 from their own PROMPT_COMMAND function, and bash-preexec runs its
  # precmd hooks before those entries. Registered as the last PROMPT_COMMAND
  # entry below, this is the final write to PS1 before bash draws the prompt;
  # the case-check keeps a static PS1 from accumulating duplicates.
  __metroterm_prompt_end() {
    local ret=$?
    case "$PS1" in
      *'\[\033]133;B\a\]'*) ;;
      *) PS1="$PS1"'\[\033]133;B\a\]' ;;
    esac
    return $ret
  }

  # The C mark carries the submitted line ($1, from bash-preexec), truncated
  # and escaped the same way as the zsh path — the Windows agent-detection
  # input (git-bash; see core::cli_agent).
  __metroterm_preexec() {
    __metroterm_cmd_active=1
    local cmd=${1:0:512}
    cmd=${cmd//\%/%25}
    cmd=${cmd//$'\e'/%1B}
    cmd=${cmd//$'\a'/%07}
    cmd=${cmd//$'\r'/%0D}
    cmd=${cmd//$'\n'/%0A}
    __metroterm_osc "133;C;$cmd"
  }

  if [[ -z "${bash_preexec_imported:-}" ]]; then
    # --- vendored from bash-preexec.sh (https://github.com/rcaloras/bash-preexec, MIT) ---
    bash_preexec_imported="defined"
    __bp_imported="$bash_preexec_imported"

    __bp_last_ret_value="$?"
    BP_PIPESTATUS=("${PIPESTATUS[@]}")
    __bp_last_argument_prev_command="$_"
    __bp_inside_precmd=0
    __bp_inside_preexec=0
    __bp_preexec_interactive_mode=""
    __bp_install_string=$'__bp_trap_string="$(trap -p DEBUG)"\ntrap - DEBUG\n__bp_install'

    declare -a precmd_functions
    declare -a preexec_functions

    __bp_require_not_readonly() {
      local var
      for var; do
        if ! ( unset "$var" 2> /dev/null ); then
          echo "bash-preexec requires write access to ${var}" >&2
          return 1
        fi
      done
    }

    __bp_trim_whitespace() {
      local var=${1:?} text=${2:-}
      text="${text#"${text%%[![:space:]]*}"}"
      text="${text%"${text##*[![:space:]]}"}"
      printf -v "$var" '%s' "$text"
    }

    __bp_sanitize_string() {
      local var=${1:?} text=${2:-} sanitized
      __bp_trim_whitespace sanitized "$text"
      sanitized=${sanitized%;}
      sanitized=${sanitized#;}
      __bp_trim_whitespace sanitized "$sanitized"
      printf -v "$var" '%s' "$sanitized"
    }

    __bp_interactive_mode() { __bp_preexec_interactive_mode="on"; }

    __bp_precmd_invoke_cmd() {
      __bp_last_ret_value="$?" BP_PIPESTATUS=("${PIPESTATUS[@]}")
      if (( __bp_inside_precmd > 0 )); then return; fi
      local __bp_inside_precmd=1
      local precmd_function
      for precmd_function in "${precmd_functions[@]}"; do
        if type -t "$precmd_function" 1>/dev/null; then
          __bp_set_ret_value "$__bp_last_ret_value" "$__bp_last_argument_prev_command"
          "$precmd_function"
        fi
      done
      __bp_set_ret_value "$__bp_last_ret_value"
    }

    __bp_set_ret_value() { return ${1:+"$1"}; }

    __bp_in_prompt_command() {
      local prompt_command_array IFS=$'\n;'
      read -rd '' -a prompt_command_array <<< "${PROMPT_COMMAND[*]:-}"
      local trimmed_arg
      __bp_trim_whitespace trimmed_arg "${1:-}"
      local command trimmed_command
      for command in "${prompt_command_array[@]:-}"; do
        __bp_trim_whitespace trimmed_command "$command"
        if [[ "$trimmed_command" == "$trimmed_arg" ]]; then return 0; fi
      done
      return 1
    }

    __bp_preexec_invoke_exec() {
      __bp_last_argument_prev_command="${1:-}"
      if (( __bp_inside_preexec > 0 )); then return; fi
      local __bp_inside_preexec=1
      if [[ ! -t 1 && -z "${__bp_delay_install:-}" ]]; then return; fi
      if [[ -n "${COMP_LINE:-}" ]]; then return; fi
      if [[ -n "${READLINE_LINE+x}" ]]; then return; fi
      if [[ -z "${__bp_preexec_interactive_mode:-}" ]]; then
        return
      fi
      # metroterm change: a PROMPT_COMMAND entry leaves the flag alone instead of
      # spending it. Upstream checks this after clearing the flag, which loses
      # the first command of a session whenever PROMPT_COMMAND is an array with
      # entries after ours: `__bp_install` sets the flag from inside entry 0,
      # bash then runs the later entries of that same round (systemd 258's
      # 80-systemd-osc-context.sh puts one there), the first of them clears the
      # flag, and the `__bp_interactive_mode` that install appends does not run
      # until the next round — so the first line typed got no C or D mark.
      if __bp_in_prompt_command "${BASH_COMMAND:-}"; then
        return
      fi
      if [[ 0 -eq "${BASH_SUBSHELL:-}" ]]; then
        __bp_preexec_interactive_mode=""
      fi
      local this_command
      this_command=$(
        export LC_ALL=C
        HISTTIMEFORMAT='' builtin history 1 | sed '1 s/^ *[0-9][0-9]*[* ] //'
      )
      if [[ -z "$this_command" ]]; then return; fi
      local preexec_function
      local preexec_function_ret_value
      local preexec_ret_value=0
      for preexec_function in "${preexec_functions[@]:-}"; do
        if type -t "$preexec_function" 1>/dev/null; then
          __bp_set_ret_value "${__bp_last_ret_value:-}"
          "$preexec_function" "$this_command"
          preexec_function_ret_value="$?"
          if [[ "$preexec_function_ret_value" != 0 ]]; then
            preexec_ret_value="$preexec_function_ret_value"
          fi
        fi
      done
      __bp_set_ret_value "$preexec_ret_value" "$__bp_last_argument_prev_command"
    }

    __bp_install() {
      if [[ "${PROMPT_COMMAND[*]:-}" == *"__bp_precmd_invoke_cmd"* ]]; then return 1; fi
      trap '__bp_preexec_invoke_exec "$_"' DEBUG
      local prior_trap
      prior_trap=$(sed "s/[^']*'\(.*\)'[^']*/\1/" <<<"${__bp_trap_string:-}")
      unset __bp_trap_string
      if [[ -n "$prior_trap" ]]; then
        eval '__bp_original_debug_trap() {
          '"$prior_trap"'
        }'
        preexec_functions+=(__bp_original_debug_trap)
      fi
      if [[ -n "${__bp_enable_subshells:-}" ]]; then
        set -o functrace > /dev/null 2>&1
        shopt -s extdebug > /dev/null 2>&1
      fi;
      local existing_prompt_command
      existing_prompt_command="${PROMPT_COMMAND:-}"
      existing_prompt_command="${existing_prompt_command//$__bp_install_string/:}"
      existing_prompt_command="${existing_prompt_command//$'\n':$'\n'/$'\n'}"
      existing_prompt_command="${existing_prompt_command//$'\n':;/$'\n'}"
      __bp_sanitize_string existing_prompt_command "$existing_prompt_command"
      if [[ "${existing_prompt_command:-:}" == ":" ]]; then
        existing_prompt_command=
      fi
      PROMPT_COMMAND='__bp_precmd_invoke_cmd'
      PROMPT_COMMAND+=${existing_prompt_command:+$'\n'$existing_prompt_command}
      if (( BASH_VERSINFO[0] > 5 || (BASH_VERSINFO[0] == 5 && BASH_VERSINFO[1] >= 1) )); then
        PROMPT_COMMAND+=('__bp_interactive_mode')
      else
        PROMPT_COMMAND+=$'\n__bp_interactive_mode'
      fi
      precmd_functions+=(precmd)
      preexec_functions+=(preexec)
      __bp_precmd_invoke_cmd
      __bp_interactive_mode
    }

    __bp_install_after_session_init() {
      __bp_require_not_readonly PROMPT_COMMAND HISTCONTROL HISTTIMEFORMAT || return
      local sanitized_prompt_command
      __bp_sanitize_string sanitized_prompt_command "${PROMPT_COMMAND:-}"
      if [[ -n "$sanitized_prompt_command" ]]; then
        PROMPT_COMMAND=${sanitized_prompt_command}$'\n'
      fi;
      PROMPT_COMMAND+=${__bp_install_string}
    }
    # --- end vendored bash-preexec.sh ---

    __bp_install_after_session_init
  fi

  # D first (before any user precmds bash-preexec already knows about), the
  # prompt bookkeeping last — mirroring the zsh registration order.
  precmd_functions=(__metroterm_precmd_d "${precmd_functions[@]}")
  precmd_functions+=(__metroterm_precmd)
  preexec_functions+=(__metroterm_preexec)

  # B last of all: PROMPT_COMMAND entries run after bash-preexec's precmd
  # functions, and a prompt framework may rebuild PS1 in one of them. Appended
  # to the end of PROMPT_COMMAND (array form on bash >= 5.1, scalar otherwise)
  # so it is the final write to PS1 before the prompt is drawn.
  if [[ "$(declare -p PROMPT_COMMAND 2>/dev/null)" == "declare -a"* ]]; then
    PROMPT_COMMAND+=(__metroterm_prompt_end)
  else
    PROMPT_COMMAND+=$'\n__metroterm_prompt_end'
  fi
fi
# --- end metroterm shell integration ---
"#;

const POWERSHELL_INTEGRATION: &str = r#"
# --- metroterm shell integration (PowerShell) ---
if (-not $env:METROTERM_SHELL_INTEGRATION) {
  $env:METROTERM_SHELL_INTEGRATION = '1'

  $global:__MetrotermEsc = [char]0x1b
  $global:__MetrotermBel = [char]0x07
  # Whatever prompt the user's profile settled on; we call through to it.
  $global:__MetrotermOrigPrompt = $function:prompt
  # Gates the D marker so the first prompt (no command yet) emits no bogus exit.
  $global:__MetrotermCmdActive = $false

  # Who and where, for the OSC 7 host and the OSC 0 title. Read through .NET
  # rather than the USERNAME / COMPUTERNAME / USERPROFILE environment variables:
  # those spellings exist only on Windows, and on macOS and Linux all three come
  # back empty, which left every pwsh pane there titled `@:` followed by a full
  # un-abbreviated path (issue #583). $HOME is PowerShell's own automatic
  # variable and is right on every platform. Resolved once — none of the three
  # changes within a session.
  $global:__MetrotermUser = [Environment]::UserName
  $global:__MetrotermHost = [Environment]::MachineName
  $global:__MetrotermHome = if ($HOME) { $HOME.Replace('\', '/').TrimEnd('/') } else { '' }

  function global:prompt {
    # $? first: an assignment sets $? to true, so read it before anything else.
    $ok = $?
    $lastExit = $LASTEXITCODE

    if ($global:__MetrotermCmdActive) {
      $global:__MetrotermCmdActive = $false
      # $? is the reliable success signal; $LASTEXITCODE can be stale, so only
      # trust it when $? already says the command failed.
      $code = if ($ok) { 0 } elseif ($lastExit) { $lastExit } else { 1 }
      Write-Host -NoNewline "$($global:__MetrotermEsc)]133;D;$code$($global:__MetrotermBel)"
    }

    # cwd + title, for real filesystem locations only.
    if ($PWD.Provider.Name -eq 'FileSystem') {
      $fsPath = $PWD.ProviderPath

      # OSC 7 cwd. Escape a literal % as %25 (the daemon percent-decodes the
      # payload) and use forward slashes. Force one leading slash so a Windows
      # drive path (`C:/…`) becomes `/C:/…` — the absolute-path shape the URI
      # expects — while a POSIX path keeps its single slash instead of doubling it.
      $p = $fsPath.Replace('%', '%25').Replace('\', '/')
      if (-not $p.StartsWith('/')) { $p = '/' + $p }
      Write-Host -NoNewline "$($global:__MetrotermEsc)]7;file://$($global:__MetrotermHost)$p$($global:__MetrotermBel)"

      # OSC 0 window/tab title "user@host:dir". Neither a PowerShell profile nor
      # pwsh itself sets a useful title — on macOS pwsh emits an *empty* OSC 0 —
      # so without this every metroterm tab running PowerShell stays generic, on every
      # platform. Forward slashes (so metroterm's tab-label parser can take the last
      # path segment) and home shown as `~`. Re-emitted each prompt so it tracks
      # cwd; a full-screen app's own title still overrides it while it runs.
      #
      # The home match needs the separator, not just the prefix: with a home of
      # `/Users/ann`, a bare StartsWith also swallows `/Users/annex`, retitling it
      # `~ex`.
      $titlePath = $fsPath.Replace('\', '/')
      if ($global:__MetrotermHome -and ($titlePath -eq $global:__MetrotermHome -or
          $titlePath.StartsWith($global:__MetrotermHome + '/'))) {
        $titlePath = '~' + $titlePath.Substring($global:__MetrotermHome.Length)
      }
      Write-Host -NoNewline "$($global:__MetrotermEsc)]0;$($global:__MetrotermUser)@$($global:__MetrotermHost):$titlePath$($global:__MetrotermBel)"
    }

    # Restore the captured status so the user's own prompt sees the real result,
    # then re-restore $LASTEXITCODE afterwards in case the prompt clobbered it.
    $global:LASTEXITCODE = $lastExit
    if (-not $ok) { Write-Error '' -ErrorAction Ignore }
    $base = & $global:__MetrotermOrigPrompt
    if ($base -is [array]) { $base = $base -join [char]0x0a }
    $global:LASTEXITCODE = $lastExit

    "$($global:__MetrotermEsc)]133;A$($global:__MetrotermBel)$base$($global:__MetrotermEsc)]133;B$($global:__MetrotermBel)"
  }

  # C (command output begins): wrap PSReadLine's line reader. Force-load the
  # module first so the function exists even if the host hasn't imported it yet;
  # all best-effort (an empty Enter submits no command, so it arms nothing).
  Import-Module PSReadLine -ErrorAction SilentlyContinue
  if ((Test-Path Function:\PSConsoleHostReadLine) -and -not $global:__MetrotermReadLineWrapped) {
    $global:__MetrotermReadLineWrapped = $true
    $global:__MetrotermOrigReadLine = $function:global:PSConsoleHostReadLine
    function global:PSConsoleHostReadLine {
      $line = & $global:__MetrotermOrigReadLine
      if (-not [string]::IsNullOrWhiteSpace($line)) {
        $global:__MetrotermCmdActive = $true
        # Carry the submitted line on the C mark (metroterm extension): the daemon
        # detects coding agents from it on Windows, where ConPTY exposes no
        # foreground process group to read an argv from. Truncated (detection
        # only reads the front) and percent-encoded so the payload can't carry
        # a raw `;`, ESC or BEL into the OSC framing. The cut can split a
        # surrogate pair, and a lone high surrogate makes EscapeDataString
        # throw on .NET Framework (PS 5.1) — inside this wrapper that would
        # swallow the submitted line, so drop it and keep the whole mark
        # best-effort: a plain `C` still flips the prompt state.
        $cmd = if ($line.Length -gt 512) { $line.Substring(0, 512) } else { $line }
        if ([char]::IsHighSurrogate($cmd[$cmd.Length - 1])) {
          $cmd = $cmd.Substring(0, $cmd.Length - 1)
        }
        try {
          $cmd = [Uri]::EscapeDataString($cmd)
          Write-Host -NoNewline "$($global:__MetrotermEsc)]133;C;$cmd$($global:__MetrotermBel)"
        } catch {
          Write-Host -NoNewline "$($global:__MetrotermEsc)]133;C$($global:__MetrotermBel)"
        }
      }
      $line
    }
  }
}
# --- end metroterm shell integration ---
"#;

const NUSHELL_INTEGRATION: &str = r#"
# --- metroterm shell integration (nushell) ---
# Guard on emptiness (`== ""`), not mere definedness, exactly like the other
# shells: setup() resets the sentinel to an empty-but-exported value at each
# spawn boundary, and a nested `nu` inherits the set `1` without re-installing.
if (($env.METROTERM_SHELL_INTEGRATION? | default "") == "") {
  $env.METROTERM_SHELL_INTEGRATION = "1"

  # metroterm restores the user's own config.nu at this placeholder — `source` is
  # evaluated at parse time, so the wrapper can only name a file that provably
  # exists; the Rust side resolves the path (the same resolution
  # `$nu.default-config-dir` performs) and substitutes a literal, or a no-op
  # line when there is no config.nu. The order is load-bearing: a config.nu
  # conventionally ends with a wholesale `$env.config = {...}` that would
  # clobber every hook added below, so the hooks must come after it.
  __METROTERM_SOURCE_USER_CONFIG__

  # Hooks live in `$env.config.hooks` as lists. Ensure the skeleton exists
  # before appending to it — a minimal config, or none at all, leaves it
  # missing, and a bare assignment would error instead of creating it.
  if (($env.config.hooks? | default {}) | is-empty) {
    $env.config = ($env.config | upsert hooks { pre_prompt: [], pre_execution: [], env_change: {} })
  }

  $env.config.hooks.pre_prompt = ($env.config.hooks.pre_prompt | default [] | append {||
    # OSC 133 prompt-start (A) and the previous command's exit (D). D is gated
    # on a flag the pre_execution hook arms, so the very first prompt emits no
    # bogus exit status — the same rule every other integration follows.
    let __metroterm_osc = {|__metroterm_payload| print -n $"(ansi osc)($__metroterm_payload)(char bel)" }
    if ($env.__metroterm_cmd_active? | default false) {
      hide-env __metroterm_cmd_active
      do $__metroterm_osc $"133;D;($env.LAST_EXIT_CODE? | default 0)"
    }
    # OSC 7 cwd, so the daemon tracks the pane's directory across `cd`. The
    # payload is percent-decoded on the daemon side, so a literal `%` must be
    # escaped as %25, and a Windows drive path needs the leading slash that
    # makes `C:/…` an absolute URI path (`/C:/…`). Backslashes are separators
    # only on Windows — a Unix path may legally contain one, so that
    # translation is gated on the platform the way nu's own OSC 7 gates it.
    let __metroterm_path = if (($nu.os-info.name? | default '') == 'windows') {
      ($env.PWD | str replace -a '\' '/' | str replace -a '%' '%25')
    } else {
      ($env.PWD | str replace -a '%' '%25')
    }
    let __metroterm_path = if ($__metroterm_path | str starts-with '/') { $__metroterm_path } else { '/' + $__metroterm_path }
    do $__metroterm_osc $"7;file://($env.COMPUTERNAME? | default 'localhost')($__metroterm_path)"
    do $__metroterm_osc "133;A"
  })

  # OSC 133 command-output-begins (C) plus the flag that gates the D report.
  # Nushell's pre_execution hook receives no command text, so C carries no
  # payload — the daemon still flips to "command running" on the bare mark.
  $env.config.hooks.pre_execution = ($env.config.hooks.pre_execution | default [] | append {||
    $env.__metroterm_cmd_active = true
    print -n $"(ansi osc)133;C(char bel)"
  })

  # OSC 133 prompt-end (B) must land after the very last prompt character, and
  # the only hook-shaped place Nushell runs at that point is prompt_indicator —
  # so wrap it, but only when the config defines one. A missing indicator is
  # the built-in default prompt's to render (recent Nushells draw it and their
  # own B mark themselves), and replacing it here would erase the glyph.
  if ((($env.config.prompt_indicator? | default null) | describe) != 'nothing') {
    let __metroterm_orig_indicator = $env.config.prompt_indicator
    $env.config.prompt_indicator = {||
      let __metroterm_ind = match ($__metroterm_orig_indicator | describe) {
        'closure' => (do $__metroterm_orig_indicator)
        _ => $__metroterm_orig_indicator
      }
      $"($__metroterm_ind)(ansi osc)133;B(char bel)"
    }
  }
}
# --- end metroterm shell integration ---
"#;

fn zsh_redirectors() -> [(&'static str, String); 4] {
    let redirect = |name: &str, tail: &str| {
        format!(
            "__metroterm_ztmp=$ZDOTDIR\n\
             if [[ -n \"$METROTERM_USER_ZDOTDIR\" ]]; then ZDOTDIR=$METROTERM_USER_ZDOTDIR; else unset ZDOTDIR; fi\n\
             [[ -f \"${{ZDOTDIR:-$HOME}}/{name}\" ]] && source \"${{ZDOTDIR:-$HOME}}/{name}\"\n\
             {tail}ZDOTDIR=$__metroterm_ztmp\n\
             unset __metroterm_ztmp\n"
        )
    };
    [
        (
            ".zshenv",
            redirect(
                ".zshenv",
                "export METROTERM_USER_ZDOTDIR=${ZDOTDIR:-$HOME}\n",
            ),
        ),
        (".zprofile", redirect(".zprofile", "")),
        (
            ".zshrc",
            format!("{}{ZSH_INTEGRATION}", redirect(".zshrc", "")),
        ),
        (".zlogin", redirect(".zlogin", "")),
    ]
}

pub struct Injection {
    pub env: HashMap<String, String>,
    pub args: Vec<String>,
    pub replaces_argv: bool,
    /// Throwaway directory holding the generated startup files. The scripts
    /// reach it through `env`, never through the child's cwd; the caller wraps
    /// it in an [`InjectionDir`] so it is removed when the shell exits.
    pub dir: Option<PathBuf>,
}

/// Owns a spawn's throwaway startup directory and deletes it when dropped.
///
/// The PTY reader thread holds one for the life of the child, so the files
/// survive startup and are removed only after the child has been reaped. Any
/// early failure while building the PTY also drops it, so a spawn that never
/// reaches the shell does not leave the directory behind.
#[derive(Debug, Default)]
pub(crate) struct InjectionDir(Option<PathBuf>);

impl InjectionDir {
    pub(crate) fn new(dir: Option<PathBuf>) -> Self {
        Self(dir)
    }
}

impl Drop for InjectionDir {
    fn drop(&mut self) {
        if let Some(dir) = self.0.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// The shell a local pane falls back to when the profile names none. Matches
/// `open_local_pty`'s own resolution so `shell_kind(None)` inspects the same
/// program the PTY is about to exec.
fn login_shell() -> String {
    #[cfg(not(windows))]
    {
        std::env::var("SHELL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "/bin/sh".to_owned())
    }
    #[cfg(windows)]
    {
        std::env::var("COMSPEC")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "cmd.exe".to_owned())
    }
}

const ZDOTDIR_PREFIX: &str = "metroterm-zdotdir-";

pub(crate) fn is_our_zdotdir(path: &str) -> bool {
    Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with(ZDOTDIR_PREFIX))
}

fn real_user_zdotdir() -> Option<String> {
    if let Ok(z) = std::env::var("METROTERM_USER_ZDOTDIR") {
        if !z.is_empty() {
            return Some(z);
        }
    }
    std::env::var("ZDOTDIR")
        .ok()
        .filter(|z| !z.is_empty() && !is_our_zdotdir(z))
}

enum ShellKind {
    Zsh,
    Bash,
    Fish,
    PowerShell,
    Nushell,
    Wsl,
}

fn shell_kind(program: Option<&str>) -> Option<ShellKind> {
    let owned = match program {
        Some(p) => p.to_string(),
        None => login_shell(),
    };
    let base = Path::new(&owned)
        .file_name()?
        .to_str()?
        .to_ascii_lowercase();
    match base.strip_suffix(".exe").unwrap_or(&base) {
        "zsh" => Some(ShellKind::Zsh),
        "bash" if cfg!(windows) && !is_msys_bash(&owned) => None,
        "bash" => Some(ShellKind::Bash),
        "fish" => Some(ShellKind::Fish),
        "powershell" | "pwsh" => Some(ShellKind::PowerShell),
        "nu" => Some(ShellKind::Nushell),
        "wsl" => Some(ShellKind::Wsl),
        _ => None,
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn wsl_distro(args: &[String]) -> Option<String> {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--distribution" || a == "-d" {
            return it.next().cloned();
        }
        if let Some(v) = a.strip_prefix("--distribution=") {
            return Some(v.to_string());
        }
    }
    None
}

#[cfg_attr(not(windows), allow(dead_code))]
fn wslenv_with(existing: Option<&str>, additions: &[&str]) -> String {
    let mut out: Vec<String> = existing
        .unwrap_or("")
        .split(':')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    for add in additions {
        let name = add.split('/').next().unwrap_or(add);
        if !out.iter().any(|e| e.split('/').next().unwrap_or(e) == name) {
            out.push((*add).to_string());
        }
    }
    out.join(":")
}

fn is_msys_bash(program: &str) -> bool {
    if !cfg!(windows) {
        return true;
    }
    let normalized = program.replace('/', "\\").to_ascii_lowercase();
    let Some((dir, _)) = normalized.rsplit_once('\\') else {
        return false;
    };
    let system_root = std::env::var("SystemRoot")
        .unwrap_or_else(|_| r"C:\Windows".to_string())
        .replace('/', "\\")
        .to_ascii_lowercase();
    let system_root = system_root.trim_end_matches('\\');
    !(dir == system_root || dir.starts_with(&format!("{system_root}\\")))
}

fn throwaway_dir(prefix: &str) -> Option<PathBuf> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut dir = std::env::temp_dir();
    dir.push(format!("{prefix}{}-{seq}", std::process::id()));
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// Creates a throwaway directory and fills it with `files`. A write failure
/// removes the directory before returning `None`, so a spawn that gives up
/// partway does not abandon it.
fn throwaway_dir_with<'a>(
    prefix: &str,
    files: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Option<PathBuf> {
    let dir = throwaway_dir(prefix)?;
    for (name, contents) in files {
        if std::fs::write(dir.join(name), contents).is_err() {
            let _ = std::fs::remove_dir_all(&dir);
            return None;
        }
    }
    Some(dir)
}

fn setup_zsh() -> Option<Injection> {
    let redirectors = zsh_redirectors();
    let dir = throwaway_dir_with(
        ZDOTDIR_PREFIX,
        redirectors
            .iter()
            .map(|(name, contents)| (*name, contents.as_str())),
    )?;

    let mut env = HashMap::new();
    if let Some(user_zdotdir) = real_user_zdotdir() {
        env.insert("METROTERM_USER_ZDOTDIR".to_string(), user_zdotdir);
    }
    env.insert("ZDOTDIR".to_string(), dir.to_string_lossy().into_owned());

    Some(Injection {
        env,
        args: Vec::new(),
        replaces_argv: false,
        dir: Some(dir),
    })
}

fn setup_fish() -> Option<Injection> {
    Some(Injection {
        env: HashMap::new(),
        args: vec!["-C".to_string(), FISH_INTEGRATION.to_string()],
        replaces_argv: false,
        dir: None,
    })
}

fn setup_powershell() -> Option<Injection> {
    Some(Injection {
        env: HashMap::new(),
        args: vec![
            "-NoLogo".to_string(),
            "-NoExit".to_string(),
            "-EncodedCommand".to_string(),
            powershell_encoded_command(POWERSHELL_INTEGRATION),
        ],
        replaces_argv: false,
        dir: None,
    })
}

/// Nushell has no environment variable that redirects its config file the way
/// ZDOTDIR does for zsh, so the injection rides `--config` instead: a
/// throwaway config.nu that sources the user's real one and then appends the
/// OSC hooks. The `dir` is what makes the file disappear when the pane closes.
///
/// Trade-off, inherent to `--config`: `$nu.config-path` points at the wrapper,
/// so `config nu` inside the pane edits a file that vanishes with it. The zsh
/// path dodges the analogue by restoring ZDOTDIR after startup; Nushell's
/// `$nu.*` paths are immutable, so this is accepted rather than fought.
fn setup_nushell() -> Option<Injection> {
    setup_nushell_with(nushell_user_config_path().as_deref())
}

/// Split from `setup_nushell` so a test can drive the whole wrapper against a
/// config.nu of its own without writing into the real one.
fn setup_nushell_with(user_config: Option<&Path>) -> Option<Injection> {
    let config = nushell_config_script_with(user_config);
    let dir = throwaway_dir_with("metroterm-nu-", [("config.nu", config.as_str())])?;
    let config = dir.join("config.nu");

    Some(Injection {
        env: HashMap::new(),
        args: vec![
            "--config".to_string(),
            config.to_string_lossy().into_owned(),
        ],
        replaces_argv: false,
        dir: Some(dir),
    })
}

/// The wrapper config.nu: the user's real config.nu sourced back in when it
/// exists, then the OSC hooks. `source` is a parse-time construct in Nushell —
/// it cannot be guarded at runtime or name a missing file — so the path is
/// resolved and substituted here, and a machine without a config.nu gets a
/// no-op line instead.
fn nushell_config_script_with(user_config: Option<&Path>) -> String {
    let source = match user_config {
        Some(path) => format!("source {}", nu_string_literal(&path.to_string_lossy())),
        None => "# no user config.nu to restore".to_string(),
    };
    NUSHELL_INTEGRATION.replace("__METROTERM_SOURCE_USER_CONFIG__", &source)
}

/// Where nu would load its config.nu from. Only a file that exists comes
/// back — the wrapper's `source` cannot name one that is not there.
fn nushell_user_config_path() -> Option<PathBuf> {
    let config = nushell_config_dir()?.join("config.nu");
    config.is_file().then_some(config)
}

/// nu's own config directory, resolved the way nu resolves it. Getting this
/// wrong is silent and total: the wrapper reports "no config.nu to restore"
/// for a user who has one, and `nu --config` then replaces their config with
/// one that never sources it.
///
/// nu-path's `configurable_dir_path` consults `$XDG_CONFIG_HOME` on *every*
/// platform, Windows included, and only when it is non-empty **and** absolute;
/// anything else falls through to `dirs::config_dir()`.
fn nushell_config_dir() -> Option<PathBuf> {
    nushell_config_dir_from(
        std::env::var_os("XDG_CONFIG_HOME").as_deref(),
        platform_config_dir(),
    )
}

fn nushell_config_dir_from(
    xdg_config_home: Option<&std::ffi::OsStr>,
    platform_default: Option<PathBuf>,
) -> Option<PathBuf> {
    let base = match xdg_config_home {
        Some(xdg) if !xdg.is_empty() && Path::new(xdg).is_absolute() => PathBuf::from(xdg),
        _ => platform_default?,
    };
    Some(base.join("nushell"))
}

/// `dirs::config_dir()` — what nu falls back to. Note this is **not** where
/// metroterm keeps its own config (`~/.config/metroterm` on macOS too); nu follows the
/// platform convention, and the two are only the same directory on Linux.
#[cfg(windows)]
fn platform_config_dir() -> Option<PathBuf> {
    // `dirs` asks Windows for FOLDERID_RoamingAppData; `%APPDATA%` is the
    // same directory in every environment metroterm can spawn a pane in.
    std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

#[cfg(target_os = "macos")]
fn platform_config_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty())?;
    Some(PathBuf::from(home).join("Library/Application Support"))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn platform_config_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty())?;
    Some(PathBuf::from(home).join(".config"))
}

/// A Nushell string literal for `path`. Single quotes are fully literal in
/// Nushell, so they are the default; a path that contains an apostrophe (legal
/// on Windows) falls back to double quotes with backslash escaping.
fn nu_string_literal(path: &str) -> String {
    if !path.contains('\'') {
        return format!("'{path}'");
    }
    let escaped = path
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('$', "\\$");
    format!("\"{escaped}\"")
}

fn powershell_encoded_command(script: &str) -> String {
    let utf16le: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    base64_encode(&utf16le)
}

fn base64_encode(input: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[((n >> 18) & 0x3f) as usize] as char);
        out.push(ALPHABET[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn bash_rcfile() -> String {
    format!(
        r#"
# Replays what a real *login* shell would have sourced, in the same order —
# necessary because metroterm spawns bash non-login (see shell_integration.rs) so
# that --rcfile is honored at all; bash silently ignores it for login shells.
#
# ~/.bashrc needs both halves of a rule that cannot be written as a static
# order, because the two shapes in the wild want opposite things:
#
#   * a ~/.bash_profile that forwards to ~/.bashrc (the common case, and what
#     every "put this in your .bash_profile" guide produces). Sourcing ~/.bashrc
#     again afterwards runs the user's whole file twice: banners print twice,
#     completions get sourced twice, anything appending to PROMPT_COMMAND stacks.
#   * a ~/.bash_profile that does *not* forward — written by someone whose
#     terminal spawns non-login shells, so ~/.bashrc always arrived on its own
#     and the profile only ever had to hold login-time settings. Dropping
#     ~/.bashrc from the chain would take that user's aliases, prompt and
#     completions away entirely.
#
# So watch instead of guess: wrap `source`/`.` for the length of the chain, note
# whether ~/.bashrc came through, and fill it in afterwards only if it did not.
# `~` is already expanded to $HOME by the time the wrapper sees $1, so matching
# on the trailing path component covers `. ~/.bashrc`, `source "$HOME/.bashrc"`
# and a spelled-out absolute path alike.
__metroterm_bashrc=0
source() {{ case "${{1-}}" in */.bashrc|.bashrc) __metroterm_bashrc=1;; esac; builtin source "$@"; }}
.() {{ case "${{1-}}" in */.bashrc|.bashrc) __metroterm_bashrc=1;; esac; builtin . "$@"; }}
if [[ -f /etc/profile ]]; then source /etc/profile; fi
if [[ -f ~/.bash_profile ]]; then
  source ~/.bash_profile
elif [[ -f ~/.bash_login ]]; then
  source ~/.bash_login
elif [[ -f ~/.profile ]]; then
  source ~/.profile
fi
unset -f source .
if [[ $__metroterm_bashrc == 0 && -f ~/.bashrc ]]; then source ~/.bashrc; fi
unset __metroterm_bashrc
{BASH_INTEGRATION}"#
    )
}

fn bash_path(path: &Path) -> String {
    let s = path.to_string_lossy().into_owned();
    if cfg!(windows) {
        s.replace('\\', "/")
    } else {
        s
    }
}

fn setup_bash() -> Option<Injection> {
    let rcfile_contents = bash_rcfile();
    let dir = throwaway_dir_with("metroterm-bashrc-", [("bashrc", rcfile_contents.as_str())])?;
    let rcfile = dir.join("bashrc");

    Some(Injection {
        env: HashMap::new(),
        args: vec!["--rcfile".to_string(), bash_path(&rcfile), "-i".to_string()],
        replaces_argv: true,
        dir: Some(dir),
    })
}

const WSL_RCFILE_ENV: &str = "METROTERM_RC";

/// Where the zsh redirectors landed, in the Windows spelling `WSLENV`'s `/p`
/// translates for the distro.
///
/// Deliberately not `ZDOTDIR`: everything in this map is handed to *every* WSL
/// pane, and a bash or fish distro that found a `ZDOTDIR` in its environment
/// would carry it into any `zsh` started inside it. The bootstrap decides
/// whether this becomes `ZDOTDIR`, and it only decides that for a zsh distro.
const WSL_ZDOTDIR_ENV: &str = "METROTERM_ZDOTDIR";

/// POSIX single-quoting, for a body some other shell has to re-parse.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The bootstrap `sh` runs inside the distro. `$SHELL` is the only place the
/// user's real shell is named, so every arm dispatches on it: bash re-execs
/// through the rcfile written on the Windows side, zsh points `ZDOTDIR` at the
/// redirectors written beside it, fish carries its integration inline the way
/// `remote::bootstrap_command` does over SSH, and anything else falls back to a
/// plain login shell.
///
/// Both file-backed arms ask whether what they were handed is really there
/// before trusting it. The files live on the Windows side and reach the distro
/// over `/mnt`, which is not a given: automount can be off, `/etc/wsl.conf` can
/// move the root, and a distro can have no drvfs at all. Unguarded, bash is
/// handed a `--rcfile` it cannot read — which it ignores in silence, taking the
/// user's own `.bashrc` down with it, because metroterm starts it non-login so that
/// `--rcfile` is honoured at all — and zsh is pointed at a `ZDOTDIR` that does
/// not exist, which takes every startup file the user wrote with it. Guarded,
/// such a distro gets the plain login shell it had before any of this: no
/// integration, but the startup files a bare `wsl.exe` pane reads, which is the
/// failure worth having.
///
/// `sh` parses this script, so the fish body is POSIX-quoted here — unlike the
/// SSH path, where the far end's own login shell parses the bootstrap and
/// `remote::fish_bootstrap` has to quote it the way fish reads quotes.
#[cfg_attr(not(windows), allow(dead_code))]
fn wsl_exec_script() -> String {
    format!(
        concat!(
            r#"case "${{SHELL:-}}" in "#,
            r#"*/bash) [ -r "${{METROTERM_RC:-}}" ] && exec "$SHELL" --rcfile "$METROTERM_RC" -i; "#,
            r#"exec "$SHELL" -l ;; "#,
            r#"*/zsh) [ -n "${{METROTERM_ZDOTDIR:-}}" ] && [ -r "$METROTERM_ZDOTDIR/.zshrc" ] "#,
            r#"&& export ZDOTDIR="$METROTERM_ZDOTDIR"; exec "$SHELL" -l ;; "#,
            r#"*/fish) exec "$SHELL" -C {} -l ;; "#,
            r#"*) exec "${{SHELL:-/bin/sh}}" -l ;; "#,
            "esac"
        ),
        shell_quote(FISH_INTEGRATION)
    )
}

/// The files a WSL pane needs on the Windows side, and the environment that
/// tells the distro where they are.
///
/// Split out of `setup_wsl` so that everything deciding anything is compiled
/// and tested on every platform; what stays behind the `#[cfg(windows)]` is the
/// argv and a call to this.
///
/// `METROTERM_USER_ZDOTDIR` is conspicuously absent, and that is the point.
/// `real_user_zdotdir` answers from this process's own environment, and this
/// process is on the Windows side of the boundary — the `ZDOTDIR` the user
/// actually set lives inside the distro and is a Linux path nothing out here
/// can name. A Windows path sent across would aim every redirector at a
/// directory that is not there, and the user's `.zshrc` would go missing
/// silently. Left unset, `zsh_redirectors` falls through to `${ZDOTDIR:-$HOME}`
/// — the distro's own home — and its `.zshenv` arm recaptures a relocated
/// `ZDOTDIR` from in there, which is the only side that ever knew it.
#[cfg_attr(not(windows), allow(dead_code))]
fn wsl_integration_env(dir: &Path, wslenv: Option<&str>) -> Option<HashMap<String, String>> {
    let rcfile = dir.join("bashrc");
    std::fs::write(&rcfile, bash_rcfile()).ok()?;

    let mut env = HashMap::new();
    let mut names = vec![format!("{WSL_RCFILE_ENV}/p")];
    env.insert(
        WSL_RCFILE_ENV.to_string(),
        rcfile.to_string_lossy().into_owned(),
    );

    // The zsh half is best-effort on purpose. It is the bash rcfile that a WSL
    // pane has depended on since this path existed, and failing the whole setup
    // because a second set of files could not be written would take a working
    // bash distro down with it. Nothing names the directory unless all of it
    // landed, so a half-written one is never advertised to the distro.
    if let Some(zdotdir) = wsl_zdotdir(dir) {
        env.insert(WSL_ZDOTDIR_ENV.to_string(), zdotdir);
        names.push(format!("{WSL_ZDOTDIR_ENV}/p"));
    }

    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    env.insert("WSLENV".to_string(), wslenv_with(wslenv, &names));
    Some(env)
}

/// The zsh redirectors, under the pane's own throwaway directory so that the
/// `remove_dir_all` closing the pane already takes them.
#[cfg_attr(not(windows), allow(dead_code))]
fn wsl_zdotdir(dir: &Path) -> Option<String> {
    let zdotdir = dir.join(format!("{ZDOTDIR_PREFIX}wsl"));
    std::fs::create_dir_all(&zdotdir).ok()?;
    for (name, contents) in zsh_redirectors() {
        std::fs::write(zdotdir.join(name), contents).ok()?;
    }
    Some(zdotdir.to_string_lossy().into_owned())
}

#[cfg(windows)]
fn setup_wsl(args: &[String]) -> Option<Injection> {
    let distro = wsl_distro(args);
    let dir = throwaway_dir("metroterm-wslrc-")?;
    let env = wsl_integration_env(&dir, std::env::var("WSLENV").ok().as_deref())?;

    let mut argv: Vec<String> = Vec::new();
    if let Some(d) = &distro {
        argv.push("--distribution".to_string());
        argv.push(d.clone());
    }
    if let Some(cd) = wsl_cd(args) {
        argv.push("--cd".to_string());
        argv.push(cd);
    }
    // `--` forwards the command through the distro's default shell, which makes
    // shells such as fish parse the POSIX bootstrap before `sh` can receive it.
    // `--exec` bypasses that shell and executes the bootstrap interpreter itself.
    argv.push("--exec".to_string());
    argv.push("sh".to_string());
    argv.push("-c".to_string());
    argv.push(wsl_exec_script());

    Some(Injection {
        env,
        args: argv,
        replaces_argv: true,
        dir: Some(dir),
    })
}

#[cfg_attr(not(windows), allow(dead_code))]
fn wsl_cd(args: &[String]) -> Option<String> {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--cd" {
            return it.next().cloned();
        }
        if let Some(v) = a.strip_prefix("--cd=") {
            return Some(v.to_string());
        }
    }
    None
}

#[cfg_attr(not(windows), allow(unused_variables))]
pub fn setup(program: Option<&str>, args: &[String], has_custom_args: bool) -> Option<Injection> {
    // Every shell defers to user-authored args, so the gate sits ahead of the
    // dispatch rather than once per arm — a shell added below inherits it
    // instead of having to remember it. Argv injection would collide with those
    // args outright, and even zsh's env-only ZDOTDIR swap changes which startup
    // files run. Arguments a caller's own detection supplied (Git Bash's
    // `-i -l`, a WSL row's `--distribution`) are not user-authored and must not
    // reach here as custom args; the spawn path draws that line.
    if has_custom_args {
        return None;
    }
    let mut injection = match shell_kind(program)? {
        ShellKind::Zsh => setup_zsh(),
        ShellKind::Fish => setup_fish(),
        ShellKind::Bash => setup_bash(),
        ShellKind::PowerShell => setup_powershell(),
        ShellKind::Nushell => setup_nushell(),
        #[cfg(windows)]
        ShellKind::Wsl => setup_wsl(args),
        #[cfg(not(windows))]
        ShellKind::Wsl => None,
    }?;

    injection
        .env
        .insert("METROTERM_SHELL_INTEGRATION".to_string(), String::new());

    Some(injection)
}

/// Applies an [`Injection`] to the command about to be spawned.
///
/// `resolved_program` is the program the caller decided to run. It matters
/// because an argv-replacing injection (bash, WSL) rebuilds the builder from
/// scratch, and because a builder with no argv yet — `is_default_prog()` is
/// true whenever no argument was ever pushed — cannot accept arguments until
/// it is rebuilt around that program.
pub(crate) fn apply_shell_integration(
    cmd: &mut CommandBuilder,
    resolved_program: &str,
    injection: &Injection,
) {
    if injection.replaces_argv || (cmd.is_default_prog() && !injection.args.is_empty()) {
        *cmd = CommandBuilder::new(resolved_program);
    }
    cmd.args(&injection.args);
    for (k, v) in &injection.env {
        cmd.env(k, v);
    }
}

// The remote helpers are consumed by the SSH shell start in `ssh.rs`: the
// probe identifies the far shell, and the bootstrap is exec'd in its place.
pub mod remote {
    use super::{
        FISH_INTEGRATION, POWERSHELL_INTEGRATION, bash_rcfile, powershell_encoded_command,
        shell_quote, zsh_redirectors,
    };

    /// Asks the far host which shell it runs, and is written to be read by
    /// every shell sshd might hand it to — the exec request runs through the
    /// account's default shell, and on Windows OpenSSH that is `cmd.exe /c`,
    /// `powershell.exe -c` or `pwsh -c`, not a POSIX `-c`. So it sticks to
    /// words all of them read without complaint, and each answers differently:
    ///
    /// - a POSIX shell (and fish) prints the marker, `$SHELL`, and the two
    ///   `__metroterm_ps*=` keys with nothing after the `=` (fish drops the word
    ///   outright and prints an empty line);
    /// - PowerShell has no `$SHELL` variable, so that `echo` prints nothing,
    ///   and fills the keys from its own automatic variables — the edition
    ///   (`Desktop` is Windows PowerShell 5.1, `Core` is pwsh) and the
    ///   directory its executable lives in;
    /// - cmd.exe has no `;` separator: it echoes the whole line back verbatim,
    ///   marker and all, on one line.
    ///
    /// The shape of each word is load-bearing. No quotes: Windows OpenSSH
    /// hands the command to the shell through a Win32 command line, and `"`s
    /// there are argv syntax, gone before PowerShell reads the text. No
    /// parentheses or pipes: a POSIX shell parses the whole line before
    /// running any of it, so one construct it rejects would cost the answer
    /// it does give. `key=$VAR` expands in every dialect that expands at all
    /// (PowerShell's argument mode included), the `=` ending the key.
    pub const PROBE_COMMAND: &str = "echo __metroterm_shell; echo $SHELL; \
         echo __metroterm_psedition=$PSEdition; echo __metroterm_pshome=$PSHOME";

    const PROBE_MARKER: &str = "__metroterm_shell";

    const PS_EDITION_KEY: &str = "__metroterm_psedition=";

    const PS_HOME_KEY: &str = "__metroterm_pshome=";

    const HEREDOC: &str = "__METROTERM_RC_EOF__";

    /// The longest bootstrap sent to a PowerShell host. Windows caps a
    /// process command line at 32,767 UTF-16 units, and the bootstrap rides
    /// inside two of them: sshd's `<shell> -c <bootstrap>`, then that shell's
    /// launch of the interactive PowerShell, which is a little shorter. The
    /// headroom is for sshd's part — the shell's path and switch — with room
    /// to spare for any quoting it adds. cmd.exe's far smaller 8,191 never
    /// applies: nothing is sent through cmd.
    const POWERSHELL_COMMAND_LINE_BUDGET: usize = 30_000;

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum RemoteShell {
        Zsh,
        Bash,
        Fish,
        /// Windows PowerShell or pwsh as a Windows account's default shell.
        /// The path the probe pairs with it is the executable, `C:\…\pwsh.exe`.
        PowerShell,
    }

    impl RemoteShell {
        fn from_path(path: &str) -> Option<Self> {
            match path.rsplit('/').next()? {
                "zsh" => Some(Self::Zsh),
                "bash" => Some(Self::Bash),
                "fish" => Some(Self::Fish),
                _ => None,
            }
        }
    }

    pub fn parse_probe(output: &str) -> Option<(RemoteShell, String)> {
        let mut lines = output
            .lines()
            .map(|l| l.trim_end_matches('\r').trim())
            .skip_while(|l| *l != PROBE_MARKER);
        lines.next()?;
        let lines: Vec<&str> = lines.collect();
        if let Some(exe) = powershell_from_probe(&lines) {
            return Some((RemoteShell::PowerShell, exe));
        }
        let path = *lines.iter().find(|l| !l.is_empty())?;
        if !path.starts_with('/') {
            return None;
        }
        RemoteShell::from_path(path).map(|shell| (shell, path.to_string()))
    }

    /// Whether the probe was answered by cmd.exe — Windows OpenSSH's default
    /// shell out of the box. Such a host is left a plain shell, on purpose:
    /// cmd has no hook that could carry the integration, and starting
    /// PowerShell where the account asked for cmd would change the user's
    /// shell rather than instrument it. A host whose `DefaultShell` names
    /// PowerShell gets it. Only for the log, so the absence explains itself.
    pub fn probe_answered_by_cmd(output: &str) -> bool {
        let echoed = format!("{PROBE_MARKER};");
        output.lines().any(|l| l.trim().starts_with(&echoed))
    }

    /// The PowerShell executable a probe describes, if PowerShell answered.
    ///
    /// The edition names the binary — `powershell.exe` is only ever Windows
    /// PowerShell, `pwsh` only ever Core — and `$PSHOME` is the directory it
    /// sits in, so the path is exactly the shell that ran the probe: the one
    /// the account is configured with, whatever other edition is installed
    /// beside it. A Windows host with pwsh installed but Windows PowerShell as
    /// its default stays on Windows PowerShell, just as a plain shell request
    /// would have left it.
    ///
    /// Windows hosts only. pwsh as a Unix login shell answers the probe too,
    /// but there the binary in `$PSHOME` is not always runnable on its own —
    /// a package manager's install launches it through a wrapper that sets up
    /// the .NET runtime first, and the wrapper is what `$SHELL` names, where
    /// the probe cannot read it — so such a host keeps its plain shell.
    fn powershell_from_probe(lines: &[&str]) -> Option<String> {
        let field = |key: &str| lines.iter().find_map(|l| l.strip_prefix(key));
        let edition = field(PS_EDITION_KEY)?;
        let home = field(PS_HOME_KEY)?.trim_end_matches(['/', '\\']);
        if !is_windows_path(home) || home.contains('\0') {
            return None;
        }
        match edition {
            "Desktop" => Some(format!(r"{home}\powershell.exe")),
            "Core" => Some(format!(r"{home}\pwsh.exe")),
            _ => None,
        }
    }

    /// A drive (`C:\…`, `C:/…`) or UNC (`\\server\…`) path.
    fn is_windows_path(path: &str) -> bool {
        let b = path.as_bytes();
        (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':') || path.starts_with(r"\\")
    }

    /// The script a native SSH session execs in place of a bare shell request.
    ///
    /// `start_dir` is a directory *on the remote host* — where the pane was the
    /// last time the far shell reported its cwd — and the session moves there
    /// before the user's shell is exec'd, so a redialled pane comes back where
    /// it was instead of in the login directory. It rides in the bootstrap
    /// rather than being typed at the prompt so it never shows on screen or
    /// lands in history, and a directory that has gone away since fails the
    /// `cd` quietly and leaves the session in the login directory, exactly as
    /// if nothing had been asked.
    ///
    /// The `cd` is the script's first line, ahead of the rc staging: a
    /// relative `$TMPDIR` then resolves against one directory for every line
    /// that follows, not one before the `cd` and another after it.
    pub fn bootstrap_command(
        shell: RemoteShell,
        shell_path: &str,
        start_dir: Option<&str>,
    ) -> String {
        if shell == RemoteShell::PowerShell {
            return powershell_bootstrap(shell_path, start_dir);
        }
        let mut out = start_dir
            .and_then(usable_start_dir)
            .map(|dir| cd_line(shell, dir))
            .unwrap_or_default();
        out.push_str(&match shell {
            RemoteShell::Zsh => zsh_bootstrap(shell_path),
            RemoteShell::Bash => bash_bootstrap(shell_path),
            RemoteShell::Fish => fish_bootstrap(shell_path),
            RemoteShell::PowerShell => unreachable!("returned above"),
        });
        out
    }

    /// `dir`, if it can only mean one place on the far host.
    ///
    /// Absolute paths only: a relative one would resolve against the login
    /// directory and through `CDPATH`, and a `~` would reach the shell quoted
    /// and never expand. Neither is anything OSC 7 reports, so honouring one
    /// would be a guess. A NUL cannot travel in an exec request at all.
    fn usable_start_dir(dir: &str) -> Option<&str> {
        (dir.starts_with('/') && !dir.contains('\0')).then_some(dir)
    }

    /// `builtin`, so a `cd` wrapper defined in a file the `-c` shell already
    /// read (`.zshenv`, fish's `config.fish`) cannot print, prompt or refuse;
    /// `--`, so no directory name is ever taken for an option.
    fn cd_line(shell: RemoteShell, dir: &str) -> String {
        let quoted = match shell {
            RemoteShell::Zsh | RemoteShell::Bash => shell_quote(dir),
            RemoteShell::Fish => fish_quote(dir),
            RemoteShell::PowerShell => unreachable!("PowerShell moves with Set-Location"),
        };
        format!("builtin cd -- {quoted} 2>/dev/null\n")
    }

    /// The command the host's default PowerShell runs: start a second,
    /// interactive PowerShell — the same executable — carrying the
    /// integration.
    ///
    /// A second process because Windows has no `exec`: the shell sshd started
    /// was told `-c`, which runs one command and leaves, and nothing can turn
    /// it interactive after the fact. It waits on the child and hands back its
    /// exit code, so the session ends when the user's shell does.
    ///
    /// The child is started the way a local PowerShell pane is (`-NoLogo
    /// -NoExit -EncodedCommand`), so the user's profile loads first and the
    /// integration wraps whatever prompt it settled on. The start directory
    /// rides inside the encoded script too — base64 carries any path through
    /// the Win32 command line untouched, where a literal would be at the
    /// mercy of sshd's quoting — which puts it after the profile: a profile
    /// that moves somewhere is overruled for a redialled pane, which is the
    /// point of asking for a directory at all. One that has gone away fails
    /// quietly into wherever the profile left the session.
    fn powershell_bootstrap(exe: &str, start_dir: Option<&str>) -> String {
        let build = |dir: Option<&str>| {
            let mut script = dir.map(set_location_line).unwrap_or_default();
            script.push_str(&compact_powershell(POWERSHELL_INTEGRATION));
            format!(
                "& {} -NoLogo -NoExit -EncodedCommand {}; exit $LASTEXITCODE",
                ps_quote(exe),
                powershell_encoded_command(&script)
            )
        };
        let dir = start_dir.and_then(powershell_start_dir);
        let with_dir = build(dir.as_deref());
        // A start directory long enough to push the command line past what
        // Windows will run is dropped rather than costing the session: the
        // pane opens where the login leaves it, still integrated.
        if dir.is_some() && with_dir.chars().count() > POWERSHELL_COMMAND_LINE_BUDGET {
            return build(None);
        }
        with_dir
    }

    /// `dir` as a path the far Windows host can only read as one place.
    ///
    /// The integration reports its cwd the way a `file://` URI spells a drive
    /// path — `/C:/Users/ann` — and the local side may have kept it that way
    /// (a Unix metroterm) or already unwrapped it to `C:/Users/ann` (a Windows
    /// one); both mean drive C. A UNC share comes back as `//server/share/…`.
    /// Anything else is refused as ambiguous: `/Users/ann` is relative to
    /// whichever drive is current, and a bare `C:` means wherever drive C
    /// last was.
    fn powershell_start_dir(dir: &str) -> Option<String> {
        if dir.contains('\0') {
            return None;
        }
        let drive = |b: &[u8]| {
            b.len() >= 3
                && b[0].is_ascii_alphabetic()
                && b[1] == b':'
                && matches!(b[2], b'/' | b'\\')
        };
        if drive(dir.as_bytes()) {
            return Some(dir.to_string());
        }
        if let Some(rest) = dir.strip_prefix('/')
            && drive(rest.as_bytes())
        {
            return Some(rest.to_string());
        }
        let unc = dir.replace('/', r"\");
        let (server, rest) = unc.strip_prefix(r"\\")?.split_once('\\')?;
        let share = rest.split('\\').next().unwrap_or_default();
        // `\\?\` and `\\.\` are device namespaces, not a server's shares.
        let named = |s: &str| !s.is_empty() && s != "?" && s != ".";
        (named(server) && named(share)).then_some(unc)
    }

    /// `-LiteralPath`, so brackets and `*` in a directory name are only
    /// characters; a directory that is gone is caught rather than reported,
    /// and `Stop` makes sure it is catchable — without it, a missing path is a
    /// non-terminating error that prints straight past the `try`.
    fn set_location_line(dir: &str) -> String {
        format!(
            "try {{ Set-Location -LiteralPath {} -ErrorAction Stop }} catch {{ }}\n",
            ps_quote(dir)
        )
    }

    /// PowerShell single-quoting. PowerShell takes the typographic single
    /// quotes for quote marks as well, so they are doubled along with `'`.
    fn ps_quote(s: &str) -> String {
        let mut out = String::with_capacity(s.len() + 2);
        out.push('\'');
        for c in s.chars() {
            if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
                out.push(c);
            }
            out.push(c);
        }
        out.push('\'');
        out
    }

    /// The integration with its comments, blank lines and indentation
    /// dropped. It travels as base64 of UTF-16 — each character costs 8/3 of
    /// one on the command line — and the commentary is half of it. The script
    /// has no here-strings and no string that breaks onto a line starting
    /// with `#`, so such a line is always a comment.
    fn compact_powershell(script: &str) -> String {
        let mut out = String::with_capacity(script.len());
        for line in script.lines().map(str::trim) {
            if !line.is_empty() && !line.starts_with('#') {
                out.push_str(line);
                out.push('\n');
            }
        }
        out
    }

    fn fish_quote(s: &str) -> String {
        format!("'{}'", s.replace('\\', r"\\").replace('\'', r"\'"))
    }

    fn write_file(out: &mut String, name: &str, body: &str) {
        out.push_str(&format!(
            "command cat > \"$__metroterm_d/{name}\" <<'{HEREDOC}'\n{}\n{HEREDOC}\n",
            body.trim_end_matches('\n')
        ));
    }

    fn zsh_bootstrap(shell_path: &str) -> String {
        let mut out = String::new();
        out.push_str("__metroterm_d=${TMPDIR:-/tmp}/metroterm-zdotdir-$$\n");
        out.push_str("command mkdir -p \"$__metroterm_d\" 2>/dev/null\n");

        let mut guard = String::new();
        for (name, contents) in zsh_redirectors() {
            let body = if name == ".zshrc" {
                format!("{contents}{ZSH_CLEANUP_HOOK}")
            } else {
                contents
            };
            write_file(&mut out, name, &body);
            guard.push_str(&format!("[ -s \"$__metroterm_d/{name}\" ] && "));
        }
        out.push_str(&format!(
            "{guard}export ZDOTDIR=\"$__metroterm_d\" METROTERM_RM_DIR=\"$__metroterm_d\"\n"
        ));
        out.push_str(&format!("exec {} -l\n", shell_quote(shell_path)));
        out
    }

    fn bash_bootstrap(shell_path: &str) -> String {
        let quoted = shell_quote(shell_path);
        let mut out = String::new();
        out.push_str("__metroterm_d=${TMPDIR:-/tmp}/metroterm-bashrc-$$\n");
        out.push_str("command mkdir -p \"$__metroterm_d\" 2>/dev/null\n");
        write_file(
            &mut out,
            "bashrc",
            &format!("{}{BASH_CLEANUP_HOOK}", bash_rcfile()),
        );
        out.push_str("if [ -s \"$__metroterm_d/bashrc\" ]; then\n");
        out.push_str("export METROTERM_RM_DIR=\"$__metroterm_d\"\n");
        out.push_str(&format!(
            "exec {quoted} --rcfile \"$__metroterm_d/bashrc\" -i\n"
        ));
        out.push_str("fi\n");
        out.push_str(&format!("exec {quoted} -l\n"));
        out
    }

    fn fish_bootstrap(shell_path: &str) -> String {
        format!(
            "exec {} -C {} -l\n",
            fish_quote(shell_path),
            fish_quote(FISH_INTEGRATION)
        )
    }

    const ZSH_CLEANUP_HOOK: &str = r#"
# --- metroterm remote cleanup (zsh) ---
if [[ -n "$METROTERM_RM_DIR" ]]; then
  typeset -g __metroterm_rm_dir=$METROTERM_RM_DIR
  unset METROTERM_RM_DIR
  __metroterm_rm_rcdir() {
    [[ -n "$__metroterm_rm_dir" ]] || return 0
    command rm -rf -- "$__metroterm_rm_dir"
    unset __metroterm_rm_dir
  }
  autoload -Uz add-zsh-hook
  add-zsh-hook precmd __metroterm_rm_rcdir
fi
# --- end metroterm remote cleanup ---
"#;

    const BASH_CLEANUP_HOOK: &str = r#"
# --- metroterm remote cleanup (bash) ---
if [[ -n "$METROTERM_RM_DIR" ]]; then
  __metroterm_rm_dir=$METROTERM_RM_DIR
  unset METROTERM_RM_DIR
  __metroterm_rm_rcdir() {
    [[ -n "$__metroterm_rm_dir" ]] || return 0
    command rm -rf -- "$__metroterm_rm_dir"
    unset __metroterm_rm_dir
  }
  precmd_functions+=(__metroterm_rm_rcdir)
fi
# --- end metroterm remote cleanup ---
"#;

    #[cfg(test)]
    mod tests {
        use super::super::{BASH_INTEGRATION, ZSH_INTEGRATION};
        use super::*;

        fn decode_utf16le_base64(input: &str) -> String {
            use base64::Engine as _;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(input)
                .expect("valid base64");
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .collect();
            String::from_utf16(&units).expect("valid UTF-16")
        }

        #[test]
        fn probe_parse_reads_the_line_after_the_marker() {
            assert_eq!(
                parse_probe("__metroterm_shell\n/bin/zsh\n"),
                Some((RemoteShell::Zsh, "/bin/zsh".to_string()))
            );
            assert_eq!(
                parse_probe("Welcome to prod!\n__metroterm_shell\n/usr/local/bin/fish\n"),
                Some((RemoteShell::Fish, "/usr/local/bin/fish".to_string()))
            );
            assert_eq!(
                parse_probe("__metroterm_shell\r\n/bin/bash\r\n"),
                Some((RemoteShell::Bash, "/bin/bash".to_string()))
            );
        }

        #[test]
        fn probe_parse_declines_anything_that_isnt_a_shell_we_know() {
            assert_eq!(parse_probe("__metroterm_shell\n$SHELL\n"), None);
            assert_eq!(parse_probe("__metroterm_shell\n\n"), None);
            assert_eq!(parse_probe("__metroterm_shell\n/bin/ksh\n"), None);
            assert_eq!(parse_probe("/bin/zsh\n"), None);
        }

        #[test]
        fn probe_parse_names_the_powershell_that_answered_it() {
            const WIN_PS51: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
            const WIN_PWSH: &str = r"C:\Program Files\PowerShell\7\pwsh.exe";

            // What each edition prints for PROBE_COMMAND: no line at all for
            // `echo $SHELL`, then the two keys. Windows output is CRLF.
            assert_eq!(
                parse_probe(
                    "__metroterm_shell\r\n__metroterm_psedition=Desktop\r\n\
                     __metroterm_pshome=C:\\Windows\\System32\\WindowsPowerShell\\v1.0\r\n"
                ),
                Some((RemoteShell::PowerShell, WIN_PS51.to_string()))
            );
            assert_eq!(
                parse_probe(
                    "__metroterm_shell\r\n__metroterm_psedition=Core\r\n\
                     __metroterm_pshome=C:\\Program Files\\PowerShell\\7\\\r\n"
                ),
                Some((RemoteShell::PowerShell, WIN_PWSH.to_string()))
            );
            // A profile that talks on the way in.
            assert_eq!(
                parse_probe(
                    "Loading personal and system profiles took 412ms.\r\n__metroterm_shell\r\n\
                     __metroterm_psedition=Core\r\n__metroterm_pshome=D:\\tools\\pwsh\r\n"
                ),
                Some((
                    RemoteShell::PowerShell,
                    r"D:\tools\pwsh\pwsh.exe".to_string()
                ))
            );
        }

        #[test]
        fn probe_parse_declines_powershell_answers_it_cannot_place() {
            for out in [
                // pwsh as a Unix login shell keeps its plain shell.
                "__metroterm_shell\n__metroterm_psedition=Core\n\
                 __metroterm_pshome=/opt/microsoft/powershell/7\n",
                "__metroterm_shell\n__metroterm_psedition=Desktop\n__metroterm_pshome=/opt/ps\n",
                "__metroterm_shell\n__metroterm_psedition=Core\n__metroterm_pshome=\n",
                "__metroterm_shell\n__metroterm_psedition=Classic\n__metroterm_pshome=C:\\ps\n",
                "__metroterm_shell\n__metroterm_psedition=Core\n\
                 __metroterm_pshome=relative\\ps\n",
                // Keys before the marker are someone's banner, not an answer.
                "__metroterm_psedition=Core\n__metroterm_pshome=C:\\ps\n__metroterm_shell\n",
            ] {
                assert_eq!(parse_probe(out), None, "{out:?}");
            }
        }

        #[test]
        fn probe_parse_cmd_answers_with_its_own_echo_and_is_left_alone() {
            // cmd has no `;`: the first `echo` prints the rest of the line.
            let echoed = PROBE_COMMAND.strip_prefix("echo ").unwrap();
            let out = format!("{echoed}\r\n");
            assert_eq!(parse_probe(&out), None);
            assert!(probe_answered_by_cmd(&out));
            // sshd may hand cmd the command in quotes; cmd echoes the tail one.
            assert!(probe_answered_by_cmd(&format!("{echoed}\"\r\n")));

            assert!(!probe_answered_by_cmd("__metroterm_shell\n/bin/zsh\n"));
            assert!(!probe_answered_by_cmd(
                "__metroterm_shell\n__metroterm_psedition=Core\n__metroterm_pshome=C:\\ps\n"
            ));
        }

        #[test]
        fn probe_parse_reads_posix_answers_with_the_empty_keys_trailing() {
            assert_eq!(
                parse_probe(
                    "__metroterm_shell\n/bin/zsh\n__metroterm_psedition=\n\
                     __metroterm_pshome=\n"
                ),
                Some((RemoteShell::Zsh, "/bin/zsh".to_string()))
            );
            // fish drops a word whose variable is unset: two empty lines.
            assert_eq!(
                parse_probe("__metroterm_shell\n/usr/bin/fish\n\n\n"),
                Some((RemoteShell::Fish, "/usr/bin/fish".to_string()))
            );
            // An unset $SHELL must not promote a key line to the shell path.
            assert_eq!(
                parse_probe("__metroterm_shell\n\n__metroterm_psedition=\n__metroterm_pshome=\n"),
                None
            );
        }

        #[test]
        fn bootstrap_command_zsh_gates_zdotdir_on_every_redirector_landing() {
            let script = bootstrap_command(RemoteShell::Zsh, "/bin/zsh", None);
            for name in [".zshenv", ".zprofile", ".zshrc", ".zlogin"] {
                assert!(
                    script.contains(&format!("[ -s \"$__metroterm_d/{name}\" ] &&")),
                    "missing landing check for {name}"
                );
            }
            let export = script.find("export ZDOTDIR=").expect("exports ZDOTDIR");
            let exec = script.find("exec '/bin/zsh' -l").expect("execs zsh");
            assert!(export < exec);
            assert!(script.contains("__metroterm_report_cwd"));
        }

        #[test]
        fn bootstrap_command_file_writing_scripts_end_in_a_bare_exec_of_the_users_shell() {
            for (shell, path) in [
                (RemoteShell::Zsh, "/bin/zsh"),
                (RemoteShell::Bash, "/bin/bash"),
            ] {
                let script = bootstrap_command(shell, path, None);
                let last = script.trim_end().lines().last().unwrap();
                assert_eq!(
                    last,
                    format!("exec '{path}' -l"),
                    "{shell:?} bootstrap must end by exec'ing {path} bare"
                );
            }
        }

        #[test]
        fn bootstrap_command_bash_forces_a_non_login_shell_through_the_rcfile() {
            let script = bootstrap_command(RemoteShell::Bash, "/bin/bash", None);
            assert!(script.contains("exec '/bin/bash' --rcfile \"$__metroterm_d/bashrc\" -i"));
            assert!(script.contains("source /etc/profile"));
        }

        #[test]
        fn bootstrap_command_fish_is_one_exec_carrying_the_escaped_body() {
            let script = bootstrap_command(RemoteShell::Fish, "/usr/bin/fish", None);
            assert!(script.starts_with("exec '/usr/bin/fish' -C '"));
            assert!(script.trim_end().ends_with("' -l"));
            assert!(!script.contains("mkdir"));

            assert!(script.contains(r"printf \'\\e]%s\\a\' $argv[1]"));
        }

        #[test]
        fn bootstrap_command_quoting_survives_paths_and_bodies_that_fight_back() {
            assert_eq!(shell_quote("/o'dd/zsh"), r"'/o'\''dd/zsh'");
            assert_eq!(fish_quote(r"a'b\c"), r"'a\'b\\c'");
        }

        #[test]
        fn bootstrap_command_heredoc_delimiter_cannot_appear_in_a_body_it_delimits() {
            for body in [ZSH_INTEGRATION, BASH_INTEGRATION, FISH_INTEGRATION] {
                assert!(!body.contains(HEREDOC));
            }
            assert!(!bash_rcfile().contains(HEREDOC));
        }

        /// A remote directory with everything in it that quoting has to get
        /// right: a space, a single quote, a backslash and a `$`.
        const AWKWARD_DIR: &str = r"/srv/my service/it's \n $HOME";

        #[test]
        fn bootstrap_command_a_start_dir_opens_every_bootstrap_with_one_quiet_cd() {
            for (shell, path, expected) in [
                (
                    RemoteShell::Zsh,
                    "/bin/zsh",
                    r"builtin cd -- '/srv/my service/it'\''s \n $HOME' 2>/dev/null",
                ),
                (
                    RemoteShell::Bash,
                    "/bin/bash",
                    r"builtin cd -- '/srv/my service/it'\''s \n $HOME' 2>/dev/null",
                ),
                (
                    RemoteShell::Fish,
                    "/usr/bin/fish",
                    r"builtin cd -- '/srv/my service/it\'s \\n $HOME' 2>/dev/null",
                ),
            ] {
                let script = bootstrap_command(shell, path, Some(AWKWARD_DIR));
                let (first, rest) = script.split_once('\n').expect("more than one line");
                assert_eq!(first, expected, "{shell:?}");
                assert_eq!(
                    rest,
                    bootstrap_command(shell, path, None),
                    "{shell:?}: the cd is added in front, and nothing else changes"
                );
            }
        }

        #[test]
        fn bootstrap_command_without_a_start_dir_has_no_cd_at_all() {
            for (shell, path) in [
                (RemoteShell::Zsh, "/bin/zsh"),
                (RemoteShell::Bash, "/bin/bash"),
                (RemoteShell::Fish, "/usr/bin/fish"),
            ] {
                assert!(!bootstrap_command(shell, path, None).contains("builtin cd"));
            }
        }

        #[test]
        fn bootstrap_command_ignores_a_start_dir_that_is_not_an_absolute_path() {
            for dir in ["", "~/my_service", "my_service", "./x", "/a\0b"] {
                let script = bootstrap_command(RemoteShell::Bash, "/bin/bash", Some(dir));
                assert_eq!(
                    script,
                    bootstrap_command(RemoteShell::Bash, "/bin/bash", None),
                    "{dir:?} must not be turned into a cd"
                );
            }
        }

        // --- Windows OpenSSH hosts ---

        const WIN_PS51: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
        const WIN_PWSH: &str = r"C:\Program Files\PowerShell\7\pwsh.exe";

        /// The script inside `-EncodedCommand`, and everything around it.
        fn split_powershell_bootstrap(script: &str) -> (&str, String, &str) {
            let (head, rest) = script
                .split_once("-EncodedCommand ")
                .expect("carries an encoded command");
            let (b64, tail) = rest.split_once(';').expect("ends with the exit");
            (head, decode_utf16le_base64(b64), tail)
        }

        #[test]
        fn bootstrap_command_powershell_starts_the_same_powershell_with_the_integration() {
            let script = bootstrap_command(RemoteShell::PowerShell, WIN_PWSH, None);
            assert!(
                !script.contains('\n'),
                "one line through the Win32 command line"
            );
            assert!(!script.contains('"'), "no argv quoting for sshd to eat");
            let (head, body, tail) = split_powershell_bootstrap(&script);
            assert_eq!(
                head,
                r"& 'C:\Program Files\PowerShell\7\pwsh.exe' -NoLogo -NoExit "
            );
            assert_eq!(tail, " exit $LASTEXITCODE");
            assert_eq!(body, compact_powershell(POWERSHELL_INTEGRATION));
            for needle in ["]133;A", "]133;B", "]133;C", "]133;D", "]7;file://", "]0;"] {
                assert!(body.contains(needle), "compacted away {needle}");
            }
            assert!(!body.lines().any(|l| l.starts_with('#')));

            let ps51 = bootstrap_command(RemoteShell::PowerShell, WIN_PS51, None);
            assert!(ps51.starts_with(&format!("& '{WIN_PS51}' -NoLogo -NoExit ")));
        }

        #[test]
        fn bootstrap_command_windows_start_dirs_are_taken_only_when_they_name_one_place() {
            let cases = [
                ("/C:/Users/ann/my dir", Some("C:/Users/ann/my dir")),
                ("C:/Users/ann", Some("C:/Users/ann")),
                (r"d:\work", Some(r"d:\work")),
                ("/C:/", Some("C:/")),
                ("//fs01/share/team", Some(r"\\fs01\share\team")),
                (r"\\fs01\share", Some(r"\\fs01\share")),
                // Relative to whichever drive is current.
                ("/Users/ann", None),
                // Wherever drive C last was.
                ("C:", None),
                ("/C:", None),
                ("C:Users", None),
                ("~/x", None),
                ("x", None),
                ("", None),
                ("//fs01", None),
                ("//fs01/", None),
                (r"\\?\C:\x", None),
                (r"\\.\pipe\x", None),
                ("C:/a\0b", None),
            ];
            for (dir, want) in cases {
                assert_eq!(powershell_start_dir(dir).as_deref(), want, "{dir:?}");
            }
        }

        #[test]
        fn bootstrap_command_a_start_dir_opens_the_encoded_script_with_one_quiet_set_location() {
            let dir = "/C:/Users/ann/it's ‘quoted’ $HOME";
            let script = bootstrap_command(RemoteShell::PowerShell, WIN_PWSH, Some(dir));
            let (_, body, _) = split_powershell_bootstrap(&script);
            let (first, rest) = body.split_once('\n').unwrap();
            assert_eq!(
                first,
                "try { Set-Location -LiteralPath 'C:/Users/ann/it''s ‘‘quoted’’ $HOME' \
                 -ErrorAction Stop } catch { }"
            );
            assert_eq!(rest, compact_powershell(POWERSHELL_INTEGRATION));

            for refused in ["/Users/ann", "C:", "relative"] {
                assert_eq!(
                    bootstrap_command(RemoteShell::PowerShell, WIN_PWSH, Some(refused)),
                    bootstrap_command(RemoteShell::PowerShell, WIN_PWSH, None),
                    "{refused:?} must not become a Set-Location"
                );
            }
        }

        #[test]
        fn bootstrap_command_powershell_fits_a_windows_command_line() {
            // sshd's own part: the shell's path and its `-c`.
            let sshd = WIN_PWSH.len() + " -c ".len() + 2;
            let longest_classic = format!("C:/{}", "d".repeat(257));
            for dir in [None, Some(longest_classic.as_str())] {
                let script = bootstrap_command(RemoteShell::PowerShell, WIN_PWSH, dir);
                let len = script.chars().count();
                assert!(
                    len <= POWERSHELL_COMMAND_LINE_BUDGET && len + sshd < 32_767,
                    "{len} chars with start dir {dir:?}"
                );
            }
            // A long-path-aware host can report a far longer cwd. It costs the
            // start dir, not the session.
            let huge = format!("C:/{}", "d/".repeat(8_000));
            assert_eq!(
                bootstrap_command(RemoteShell::PowerShell, WIN_PWSH, Some(&huge)),
                bootstrap_command(RemoteShell::PowerShell, WIN_PWSH, None),
            );
        }

        #[test]
        fn bootstrap_command_ps_quote_doubles_every_single_quote_powershell_honours() {
            assert_eq!(ps_quote("a'b"), "'a''b'");
            assert_eq!(ps_quote("a\u{2019}b"), "'a\u{2019}\u{2019}b'");
            assert_eq!(ps_quote(r"C:\x $y"), r"'C:\x $y'");
        }

        #[cfg(unix)]
        fn parse_check(
            shell: &str,
            syntax_only_flag: &str,
            script: &str,
        ) -> Option<(bool, String)> {
            use std::io::Write as _;
            use std::process::{Command, Stdio};

            let mut child = Command::new(shell)
                .arg(syntax_only_flag)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .ok()?;
            child
                .stdin
                .take()
                .expect("piped stdin")
                .write_all(script.as_bytes())
                .expect("write script");
            let out = child.wait_with_output().expect("wait for parse check");
            Some((
                out.status.success(),
                String::from_utf8_lossy(&out.stderr).into_owned(),
            ))
        }

        #[cfg(unix)]
        #[test]
        fn bootstrap_command_scripts_parse_under_their_real_shells() {
            let cases = [
                (RemoteShell::Zsh, "zsh", "-n", "/bin/zsh"),
                (RemoteShell::Bash, "bash", "-n", "/bin/bash"),
                (RemoteShell::Fish, "fish", "--no-execute", "/usr/bin/fish"),
            ];
            for (shell, bin, flag, path) in cases {
                for start_dir in [None, Some(AWKWARD_DIR)] {
                    let script = bootstrap_command(shell, path, start_dir);
                    if let Some((ok, stderr)) = parse_check(bin, flag, &script) {
                        assert!(
                            ok,
                            "{bin} rejected its bootstrap script (start dir {start_dir:?}):\n{stderr}"
                        );
                    }
                }
            }
        }

        /// Runs PROBE_COMMAND through every shell installed here the way sshd
        /// would (`<shell> -c <command>`), and checks each is recognised as
        /// itself. A Unix pwsh is declined like any Unix PowerShell, but what
        /// it prints shows the probe's words expand in PowerShell's argument
        /// mode — the same parser Windows PowerShell and a Windows pwsh use.
        #[cfg(unix)]
        #[test]
        fn probe_parse_real_shells_answer_as_themselves() {
            use std::process::Command;
            let run = |bin: &str, args: &[&str]| {
                Command::new(bin)
                    .args(args)
                    .arg("-c")
                    .arg(PROBE_COMMAND)
                    .env("SHELL", format!("/usr/bin/{bin}"))
                    .output()
                    .ok()
            };
            for (bin, shell) in [
                ("sh", None),
                ("dash", None),
                ("bash", Some(RemoteShell::Bash)),
                ("zsh", Some(RemoteShell::Zsh)),
                ("fish", Some(RemoteShell::Fish)),
            ] {
                let Some(out) = run(bin, &[]) else { continue };
                let parsed = parse_probe(&String::from_utf8_lossy(&out.stdout));
                assert_eq!(parsed.map(|(s, _)| s), shell, "{bin}: {out:?}");
            }
            if let Some(out) = run("pwsh", &["-NoProfile", "-NonInteractive"]) {
                let text = String::from_utf8_lossy(&out.stdout);
                let lines: Vec<&str> = text.lines().collect();
                assert_eq!(lines.first(), Some(&PROBE_MARKER), "{text:?}");
                assert_eq!(
                    lines.get(1),
                    Some(&"__metroterm_psedition=Core"),
                    "{text:?}"
                );
                let home = lines
                    .get(2)
                    .and_then(|l| l.strip_prefix(PS_HOME_KEY))
                    .unwrap_or_default();
                assert!(
                    std::path::Path::new(home).join("pwsh").is_file(),
                    "{home:?} is not pwsh's home ({text:?})"
                );
                assert_eq!(parse_probe(&text), None);
                assert!(!probe_answered_by_cmd(&text));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remove_injection_dir(injection: &Injection) {
        if let Some(dir) = &injection.dir {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn injection_env_and_args_per_shell() {
        let zsh = setup(Some("/bin/zsh"), &[], false).expect("zsh injection");
        assert!(zsh.env.contains_key("ZDOTDIR"));
        assert!(zsh.env.contains_key("METROTERM_SHELL_INTEGRATION"));
        let bash = setup(Some("/bin/bash"), &[], false).expect("bash injection");
        assert!(bash.args.iter().any(|a| a.contains("rcfile")));
        assert!(setup(Some("/bin/bash"), &["-l".into()], true).is_none());

        remove_injection_dir(&zsh);
        remove_injection_dir(&bash);
    }

    #[test]
    fn injection_dir_removes_its_directory_on_drop() {
        let dir = throwaway_dir("metroterm-test-").expect("temp dir");
        let path = dir.clone();
        assert!(path.is_dir());

        let guard = InjectionDir::new(Some(dir));
        drop(guard);
        assert!(!path.exists());

        // A shell with no generated files has nothing to remove.
        drop(InjectionDir::new(None));
    }

    #[test]
    fn apply_rebuilds_an_argless_default_prog_before_pushing_args() {
        let fish = setup(Some("/usr/bin/fish"), &[], false).expect("fish injection");
        let mut cmd = CommandBuilder::new_default_prog();
        assert!(cmd.is_default_prog());

        apply_shell_integration(&mut cmd, "/usr/bin/fish", &fish);

        assert!(!cmd.is_default_prog());
        assert_eq!(
            cmd.get_argv()
                .first()
                .map(|a| a.to_string_lossy().into_owned()),
            Some("/usr/bin/fish".to_owned())
        );
        assert!(cmd.get_argv().iter().any(|a| a == "-C"));
        assert_eq!(
            cmd.get_env("METROTERM_SHELL_INTEGRATION"),
            Some(std::ffi::OsStr::new(""))
        );
    }

    /// A prompt framework that rebuilds `PS1` from its own `PROMPT_COMMAND`
    /// entry (oh-my-bash, starship, …) must not drop the `133;B` marker.
    /// `bash-preexec` runs its precmd hooks before the user's `PROMPT_COMMAND`
    /// entries, so the marker has to be appended afterwards or `prompt_end`
    /// goes stale and the ghost suggestion never appears.
    #[cfg(unix)]
    #[test]
    fn bash_prompt_end_mark_survives_a_prompt_command_ps1_rebuild() {
        use portable_pty::{PtySize, native_pty_system};
        use std::io::{Read as _, Write as _};
        use std::sync::mpsc;
        use std::time::Duration;

        let home = tempfile::tempdir().expect("temp home");
        std::fs::write(
            home.path().join(".bashrc"),
            "PS1='base$ '\n\
             _metroterm_test_rebuild_ps1() { PS1='rebuilt$ '; }\n\
             PROMPT_COMMAND=_metroterm_test_rebuild_ps1\n",
        )
        .expect("write .bashrc");
        let rcfile = home.path().join("rc");
        std::fs::write(&rcfile, bash_rcfile()).expect("write rcfile");

        let pty = native_pty_system()
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("open pty");
        let mut cmd = CommandBuilder::new("bash");
        cmd.args(["--rcfile", rcfile.to_str().expect("utf8 rcfile"), "-i"]);
        cmd.env("HOME", home.path());
        cmd.env("SHELL", "/bin/bash");
        cmd.env("TERM", "xterm-256color");
        let mut child = pty.slave.spawn_command(cmd).expect("spawn bash");
        drop(pty.slave);

        let mut reader = pty.master.try_clone_reader().expect("reader");
        let mut writer = pty.master.take_writer().expect("writer");
        writer.write_all(b"echo hi\nexit\n").expect("write input");
        drop(writer);

        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut output = Vec::new();
            let _ = reader.read_to_end(&mut output);
            let _ = tx.send(output);
        });
        let output = match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(output) => output,
            Err(_) => {
                let _ = child.kill();
                panic!("bash did not exit; prompt-end marker test timed out");
            }
        };
        let _ = child.wait();

        let text = String::from_utf8_lossy(&output);
        let marks = text.matches("133;B").count();
        assert!(
            marks >= 2,
            "every prompt needs a prompt-end marker; saw {marks} in:\n{text}"
        );
    }
}
