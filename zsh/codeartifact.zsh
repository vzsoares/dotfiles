# `aws codeartifact login --tool npm` without --namespace makes CodeArtifact
# npm's default registry, and every npx/npm i then fails with E401 once the
# 12 h token expires. Scope the login, and drop any default left behind.
_CODEARTIFACT_SCRIPTS="${${(%):-%x}:A:h:h}/scripts"

aws() {
  local -i i login=0 npm=0 ns=0 dry=0 rc
  for ((i = 1; i <= $#; i++)); do
    case "${@[i]}" in
      codeartifact) [[ "${@[i+1]}" == login ]] && login=1 ;;
      --tool) [[ "${@[i+1]}" == npm ]] && npm=1 ;;
      --tool=npm) npm=1 ;;
      --namespace | --namespace=*) ns=1 ;;
      --dry-run) dry=1 ;;
    esac
  done

  if ((!login || !npm)); then
    command aws "$@"
    return
  fi

  if ((!ns)); then
    local namespace="${CODEARTIFACT_NPM_NAMESPACE:-@approva}"
    print -u2 "aws: added --namespace $namespace (keeps npm's default registry on npmjs)"
    command aws "$@" --namespace "$namespace"
  else
    command aws "$@"
  fi
  rc=$?

  if ((rc == 0 && !dry)); then
    # Agent shell snapshots copy this function without the global above.
    "${_CODEARTIFACT_SCRIPTS:-$HOME/code/personal/dotfiles/scripts}/npmrc-unscope.sh" "${NPM_CONFIG_USERCONFIG:-$HOME/.npmrc}" ||
      print -u2 "aws: could not clean CodeArtifact default registry from npmrc"
  fi
  return $rc
}
