# AWS
# `aws login` leaves a login_session only the AWS CLI reads, and the keys it
# vends last 15 min. Profiles used by SDKs (Terraform) wrap the -login profile:
#   credential_process = aws configure export-credentials \
#     --profile <name>-login --format process
# so every tool refreshes keys for the whole login session (~12h).
# Exported keys would override the profile and freeze, so aws-use only sets it.
aws-use() {
  unset AWS_ACCESS_KEY_ID AWS_SECRET_ACCESS_KEY AWS_SESSION_TOKEN AWS_CREDENTIAL_EXPIRATION
  export AWS_PROFILE="$1"
  if ! aws configure export-credentials --profile "$1" >/dev/null 2>&1; then
    echo "aws-use: no session for $1 — run its -go alias (aws login) first" >&2
    return 1
  fi
  echo "aws-use: $1 (keys auto-refresh until the aws login session ends)"
}

alias aws-approva-dev="aws-use approva-dev"
alias aws-approva-prod="aws-use approva-prod"
alias aws-zenhalab-prod="aws-use zenhalab-prod"

alias aws-approva-dev-go="aws login --profile approva-dev-login && aws-use approva-dev"
alias aws-approva-prod-go="aws login --profile approva-prod-login && aws-use approva-prod"
alias aws-zenhalab-prod-go="aws login --profile zenhalab-prod-login && aws-use zenhalab-prod"

# OCI session-token authentication
oci-configure() {
  local vault_settings="$HOME/.claude/second-brain.json"
  local vault_dir config_file profile region tenancy compartment
  local availability_domain subnet image

  if ! command -v jq >/dev/null; then
    echo "oci-configure: jq is required" >&2
    return 1
  fi
  if [[ ! -r "$vault_settings" ]]; then
    echo "oci-configure: missing $vault_settings" >&2
    return 1
  fi

  vault_dir=$(jq -er '.vault | strings | select(length > 0)' \
    "$vault_settings") || return 1
  config_file="$vault_dir/config/oracle-oci.json"
  if [[ ! -r "$config_file" ]]; then
    echo "oci-configure: missing private OCI config" >&2
    return 1
  fi

  profile=$(jq -er '.profile | strings | select(length > 0)' \
    "$config_file") || return 1
  region=$(jq -er '.region | strings | select(length > 0)' \
    "$config_file") || return 1
  tenancy=$(jq -er '.tenancy_ocid | strings | select(length > 0)' \
    "$config_file") || return 1
  compartment=$(jq -er '.compartment_ocid | strings | select(length > 0)' \
    "$config_file") || return 1
  availability_domain=$(jq -er \
    '.availability_domain | strings | select(length > 0)' \
    "$config_file") || return 1
  subnet=$(jq -er '.subnet_ocid | strings | select(length > 0)' \
    "$config_file") || return 1
  image=$(jq -er '.image_ocid | strings | select(length > 0)' \
    "$config_file") || return 1

  export OCI_CLI_PROFILE="$profile"
  export OCI_CLI_AUTH=security_token
  export OCI_CLI_REGION="$region"
  export OCI_TENANCY_ID="$tenancy"
  export OCI_COMPARTMENT_ID="$compartment"
  export OCI_AVAILABILITY_DOMAIN="$availability_domain"
  export OCI_SUBNET_ID="$subnet"
  export OCI_IMAGE_ID="$image"
  export OCI_SSH_PUBLIC_KEY_FILE="$HOME/.ssh/oci-zenhalab.pub"
}

oci-use() {
  oci-configure || return 1
  if ! oci session validate \
    --profile "$OCI_CLI_PROFILE" \
    --auth security_token >/dev/null 2>&1; then
    unset OCI_CLI_PROFILE OCI_CLI_AUTH OCI_CLI_REGION
    unset OCI_TENANCY_ID OCI_COMPARTMENT_ID
    echo "oci-use: no valid session — run oci-zenha-go first" >&2
    return 1
  fi
  echo "oci-use: OCI session authenticated for $OCI_CLI_PROFILE"
}

oci-login() {
  oci-configure || return 1
  local profile="$OCI_CLI_PROFILE"
  local region="$OCI_CLI_REGION"

  unset OCI_CLI_PROFILE OCI_CLI_AUTH
  oci session terminate --profile "$profile" >/dev/null 2>&1 || true

  echo "oci-login: opening OCI browser authentication for $profile" >&2
  if ! oci session authenticate \
    --region "$region" \
    --profile-name "$profile"; then
    echo "oci-login: OCI browser authentication failed" >&2
    return 1
  fi

  oci-use
}

alias oci-zenha="oci-use"
alias oci-zenha-go="oci-login"

# Tools
alias ts="tsx"
alias n="nvim"
alias tf="terraform"
alias yayu="yay --sudoloop --save --noconfirm -Syu"
# New Alacritty window that skips the tmux auto-start in .zshrc
alias notmux="NO_TMUX=1 alacritty >/dev/null 2>&1 &!"

# Python
alias sourcepy="source .venv/bin/activate"

# Scripts
alias run="$HOME/code/personal/dotfiles/scripts/run.sh"

# Codex
alias codex-yolo='codex --dangerously-bypass-approvals-and-sandbox'

# OpenCode
alias opencode-yolo='opencode --auto'

# Augment
alias agy-yolo='agy --dangerously-skip-permissions'

# Claude
alias claude-yolo='ENABLE_BACKGROUND_TASKS=1 claude --dangerously-skip-permissions --allowedTools "*"'
alias c='claude'
alias cy='claude-yolo'

# agent-manager keeps config in SQLite; export it to tracked JSON on quit
am() {
  agent-manager "$@"
  local rc=$?
  if [ $# -eq 0 ]; then
    (cd "$HOME/code/personal/dotfiles/agent-manager" && ./link export >/dev/null)
    git -C "$HOME/code/personal/dotfiles" diff --quiet -- agent-manager ||
      echo "am: settings changed, review with git diff in dotfiles"
  fi
  return $rc
}
