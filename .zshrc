# If you come from bash you might have to change your $PATH.
# export PATH=$HOME/bin:/usr/local/bin:$PATH

# Path to your oh-my-zsh installation.
export ZSH="$HOME/.oh-my-zsh"

# Set name of the theme to load --- if set to "random", it will
# load a random theme each time oh-my-zsh is loaded, in which case,
# to know which specific one was loaded, run: echo $RANDOM_THEME
# See https://github.com/ohmyzsh/ohmyzsh/wiki/Themes
ZSH_THEME="zenha"

# Set list of themes to pick from when loading at random
# Setting this variable when ZSH_THEME=random will cause zsh to load
# a theme from this variable instead of looking in $ZSH/themes/
# If set to an empty array, this variable will have no effect.
# ZSH_THEME_RANDOM_CANDIDATES=( "robbyrussell" "agnoster" )

# Uncomment the following line to use case-sensitive completion.
# CASE_SENSITIVE="true"

# Uncomment the following line to use hyphen-insensitive completion.
# Case-sensitive completion must be off. _ and - will be interchangeable.
# HYPHEN_INSENSITIVE="true"

# Uncomment one of the following lines to change the auto-update behavior
# zstyle ':omz:update' mode disabled  # disable automatic updates
# zstyle ':omz:update' mode auto      # update automatically without asking
# zstyle ':omz:update' mode reminder  # just remind me to update when it's time

# Uncomment the following line to change how often to auto-update (in days).
# zstyle ':omz:update' frequency 13

# Uncomment the following line if pasting URLs and other text is messed up.
# DISABLE_MAGIC_FUNCTIONS="true"

# Uncomment the following line to disable colors in ls.
# DISABLE_LS_COLORS="true"

# Uncomment the following line to disable auto-setting terminal title.
# DISABLE_AUTO_TITLE="true"

# Uncomment the following line to enable command auto-correction.
# ENABLE_CORRECTION="true"

# Uncomment the following line to display red dots whilst waiting for completion.
# You can also set it to another string to have that shown instead of the default red dots.
# e.g. COMPLETION_WAITING_DOTS="%F{yellow}waiting...%f"
# Caution: this setting can cause issues with multiline prompts in zsh < 5.7.1 (see #5765)
# COMPLETION_WAITING_DOTS="true"

# Uncomment the following line if you want to disable marking untracked files
# under VCS as dirty. This makes repository status check for large repositories
# much, much faster.
# DISABLE_UNTRACKED_FILES_DIRTY="true"

# Uncomment the following line if you want to change the command execution time
# stamp shown in the history command output.
# You can set one of the optional three formats:
# "mm/dd/yyyy"|"dd.mm.yyyy"|"yyyy-mm-dd"
# or set a custom format using the strftime function format specifications,
# see 'man strftime' for details.
# HIST_STAMPS="mm/dd/yyyy"

# Would you like to use another custom folder than $ZSH/custom?
ZSH_CUSTOM="$HOME/code/personal/dotfiles/zsh"

# Which plugins would you like to load?
# Standard plugins can be found in $ZSH/plugins/
# Custom plugins may be added to $ZSH_CUSTOM/plugins/
# Example format: plugins=(rails git textmate ruby lighthouse)
# Add wisely, as too many plugins slow down shell startup.
plugins=(git zsh-autosuggestions zsh-syntax-highlighting zsh-vi-mode)
fpath=(~/.zsh/completions ~/.oh-my-zsh/completions $fpath)
# Docker Desktop (macOS) drops CLI completions in ~/.docker/completions; the
# Linux package installs into the system fpath instead, so the guard makes
# this a no-op there. Must precede oh-my-zsh, which runs compinit.
[ -d "$HOME/.docker/completions" ] && fpath=("$HOME/.docker/completions" $fpath)

# Shell-side zen.json settings; must precede oh-my-zsh, which sources zsh/*.zsh
eval "$("$ZSH_CUSTOM/../scripts/config.sh" env)"

source $ZSH/oh-my-zsh.sh

# User configuration

# export MANPATH="/usr/local/man:$MANPATH"

# You may need to manually set your language environment
# export LANG=en_US.UTF-8

# Preferred editor for local and remote sessions
# if [[ -n $SSH_CONNECTION ]]; then
#   export EDITOR='vim'
# else
#   export EDITOR='mvim'
# fi

# Compilation flags
# export ARCHFLAGS="-arch x86_64"

# Set personal aliases, overriding those provided by oh-my-zsh libs,
# plugins, and themes. Aliases can be placed here, though oh-my-zsh
# users are encouraged to define aliases within the ZSH_CUSTOM folder.
# For a full list of active aliases, run `alias`.
#
# Example aliases
# alias zshconfig="mate ~/.zshrc"
# alias ohmyzsh="mate ~/.oh-my-zsh"

bindkey -e

# Aliases are in $ZSH_CUSTOM/aliases.zsh

###############################

# Configs
export VISUAL=nvim
export EDITOR="$VISUAL"
# ~/.aws/config holds account details and stays out of this public repo
export AWS_PAGER=""
# Shared provider cache for terraform and tofu (both read TF_*); .terraform
# dirs symlink into it instead of copying
export TF_PLUGIN_CACHE_DIR="$HOME/.terraform.d/plugin-cache"

# gpg-agent binds pinentry to whichever tty last told it about itself; without
# this, switching terminals/tmux panes leaves it prompting on a stale tty and
# input silently goes nowhere.
export GPG_TTY=$(tty)

# AeroSpace's exec-and-forget commands (e.g. alt-enter) can hand new terminals
# a leaked/stale TMUX var, which would otherwise make this check think it's
# already attached. Trust TMUX only if this tty is a real registered client.
in_tmux=false
if [ -n "$TMUX" ] && tmux list-clients -F '#{client_tty}' 2>/dev/null | grep -qx "$(tty)"; then
    in_tmux=true
fi
if [[ -z "$NO_TMUX" ]] && command -v tmux &> /dev/null && [[ $- == *i* ]] && [[ ! "$TERM" =~ screen ]] && [[ ! "$TERM" =~ tmux ]] && ! $in_tmux; then
    # `exec A || exec B` doesn't work here: exec already replaced this shell
    # once A launches, so if A then exits non-zero, there's nothing left to
    # run the fallback. Check first, exec exactly once.
    if tmux has-session 2>/dev/null; then
        exec tmux attach-session
    else
        exec tmux new-session
    fi
fi
unset in_tmux

export PATH=~/.npm-global/bin:$PATH

###############################

##### DEFAULT: Generated OR Paths ######

# Generated for envman. Do not edit.
[ -s "$HOME/.config/envman/load.sh" ] && source "$HOME/.config/envman/load.sh"

#deno
export DENO_INSTALL="$HOME/.deno"
export PATH="$DENO_INSTALL/bin:$PATH"

#pnpm
case "$OSTYPE" in
    darwin*) export PNPM_HOME="$HOME/Library/pnpm" ;;
    *)       export PNPM_HOME="$HOME/.local/share/pnpm" ;;
esac
case ":$PATH:" in
  *":$PNPM_HOME:"*) ;;
  *) export PATH="$PNPM_HOME:$PATH" ;;
esac
#pnpm end

#bun
export BUN_INSTALL="$HOME/.bun"
export PATH="$BUN_INSTALL/bin:$PATH"
[ -s "$BUN_INSTALL/_bun" ] && source "$BUN_INSTALL/_bun"

# Python
export POETRY_VIRTUALENVS_IN_PROJECT=true

# Scripts
export PATH="$HOME/code/personal/dotfiles/scripts:$PATH"

# Go
export GOPATH="$HOME/go"
export PATH="$GOPATH/bin:$PATH"

# Rust: cargo install puts nanduti here; appended so it shadows nothing
export PATH="$PATH:$HOME/.cargo/bin"
# nanduti's own state; set so agent-manager panes (AGENT_MANAGER_CONFIG_DIR)
# never point it at agent-manager's dir. nanduti/link refuses without it.
export NANDUTI_HOME="$HOME/.local/state/nanduti"
# Off agent-manager's tmux server (-L agentmgr) until the cutover, which
# drops this line
export NANDUTI_TMUX_SOCKET=nanduti

# Linux-only: Android SDK
# JAVA_HOME is not set here -- mise owns it (see mise/config.toml, activated
# below). Hardcoding a /usr/lib/jvm path went stale when the system JDK was
# removed, and a stale JAVA_HOME stops bundled-JRE launchers from falling back.
if [[ "$OSTYPE" == linux* ]]; then
    export ANDROID_SDK_ROOT="$HOME/Android/Sdk"
    export ANDROID_HOME="$HOME/Android/Sdk"
    export PATH="$PATH:$ANDROID_SDK_ROOT/emulator"
    export PATH="$PATH:$ANDROID_SDK_ROOT/platform-tools"
    export PATH="$PATH:$ANDROID_HOME/tools"
    export PATH="$PATH:$ANDROID_HOME/tools/bin"
    export PATH="$PATH:$HOME/android-studio/bin"
fi
export PATH="$PATH:/usr/local/go/bin"


# Machine-specific overrides (not tracked in dotfiles)
[ -f "$HOME/.zshrc.local" ] && source "$HOME/.zshrc.local"

[ -f "$HOME/.local/bin/env" ] && . "$HOME/.local/bin/env"
eval "$(mise activate zsh)"

# bun completions
[ -s "$BUN_INSTALL/_bun" ] && source "$BUN_INSTALL/_bun"
# macOS: Homebrew's shellenv normally comes from ~/.zprofile, which only login
# shells source. Re-applying it here (guarded, so it's a silent no-op on Linux)
# keeps PATH sane even if something spawns a non-login interactive shell.
[ -x /opt/homebrew/bin/brew ] && eval "$(/opt/homebrew/bin/brew shellenv)"
# macOS: Apple ships GNU Make 3.81, which can't parse `.RECIPEPREFIX` (used by
# task-flow's Makefile). Homebrew's make installs as `gmake`; its gnubin dir
# exposes it as `make`. Must come after brew shellenv to win the PATH race.
[ -d /opt/homebrew/opt/make/libexec/gnubin ] && export PATH="/opt/homebrew/opt/make/libexec/gnubin:$PATH"
# Python comes from uv only: its `python`/`python3` in ~/.local/bin must beat
# Homebrew's (kept as fontforge/yt-dlp deps), and uv must ignore system ones.
export PATH="$HOME/.local/bin:$PATH"
export UV_PYTHON_PREFERENCE=only-managed
