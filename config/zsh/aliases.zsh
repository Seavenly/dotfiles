alias ls='eza --icons=auto --group-directories-first'
alias ll='eza --icons=auto --group-directories-first --long --git'
alias la='eza --icons=auto --group-directories-first --long --git --all'
alias tree='eza --icons=auto --tree'
alias cat='bat'

export FZF_DEFAULT_OPTS="--preview 'bat --color=always --style=numbers --line-range=:500 {} 2>/dev/null || eza --tree --level=2 --color=always {} 2>/dev/null'"

# Claude Code started by hand in a Rex terminal gets Collie HQ's hooks, so Collie tracks it
# like the sessions it opens. collie-hq runs anything else (a subcommand, -p) as typed.
claude() {
  if [[ -n ${REX_BLOCK-} ]] && (( $+commands[collie-hq] )); then
    collie-hq claude "$@"
  else
    command claude "$@"
  fi
}
