#!/bin/sh
# Remove the app, the PATH link when it points into the app, and per-person setup.
set -eu

run() {
  if [ "${WAME_PKG_DRY_RUN:-}" = 1 ]; then
    printf '+'
    for arg in "$@"; do
      printf ' %s' "$arg"
    done
    printf '\n'
    return 0
  fi
  "$@"
}

if [ "${WAME_PKG_DRY_RUN:-}" != 1 ] || [ "${WAME_PKG_ASSUME_ROOT:-}" != 1 ]; then
  if [ "$(id -u)" -ne 0 ]; then
    printf '%s\n' "uninstall.sh: must be run as root" >&2
    exit 1
  fi
fi

purge=0
if [ "$#" -gt 0 ]; then
  if [ "$#" -eq 1 ] && [ "$1" = "--purge" ]; then
    purge=1
  else
    printf '%s\n' "uninstall.sh: unknown argument" >&2
    exit 1
  fi
fi

if [ "${WAME_PKG_CONSOLE_USER+x}" = x ]; then
  user=$WAME_PKG_CONSOLE_USER
else
  user=$(stat -f%Su /dev/console 2>/dev/null) || user=
fi

real=0
if [ -n "$user" ] && [ "$user" != root ] && [ "$user" != loginwindow ]; then
  real=1
fi

root=${WAME_PKG_ROOT-}
app="$root/Applications/Wame.app"
binary="$app/Contents/MacOS/wame"
link="$root/usr/local/bin/wame"

if [ "$real" -eq 1 ]; then
  if [ "${WAME_PKG_UID+x}" = x ]; then
    uid=$WAME_PKG_UID
  else
    uid=$(id -u "$user" 2>/dev/null) || uid=
  fi
  if [ -z "$uid" ]; then
    printf '%s\n' "cannot resolve uid; per-person setup skipped"
  else
    if [ "${WAME_PKG_HOME+x}" = x ]; then
      home=$WAME_PKG_HOME
    else
      raw=$(dscl . -read "/Users/$user" NFSHomeDirectory 2>/dev/null || true)
      nl='
'
      first=${raw%%"$nl"*}
      home=${first#*NFSHomeDirectory:}
      home=${home#"${home%%[![:space:]]*}"}
      home=${home%"${home##*[![:space:]]}"}
    fi
    if [ -z "$home" ]; then
      printf '%s\n' "cannot resolve home; per-person setup skipped"
    else
      shell=${WAME_PKG_USER_SHELL-}
      if [ -z "$shell" ]; then
        if [ "${WAME_PKG_DRY_RUN:-}" = 1 ]; then
          run dscl . -read "/Users/$user" UserShell
        else
          raw=$(dscl . -read "/Users/$user" UserShell 2>/dev/null || true)
          shell=${raw#*UserShell: }
        fi
      fi

      claude_out=""
      claude_ok=0
      if [ -n "$shell" ]; then
        if [ "${WAME_PKG_DRY_RUN:-}" = 1 ]; then
          run sudo -u "$user" -H "$shell" -lc "command -v claude"
          claude_out=$( "$shell" -lc 'command -v claude' </dev/null 2>/dev/null ) && claude_ok=1 || claude_ok=0
        else
          claude_out=$( sudo -u "$user" -H "$shell" -lc 'command -v claude' </dev/null 2>/dev/null ) && claude_ok=1 || claude_ok=0
        fi
      fi

      claude_dir=""
      if [ "$claude_ok" -eq 1 ]; then
        claude_line=$(printf '%s\n' "$claude_out" | tail -n 1 || true)
        case "$claude_line" in
          /*)
            case "$claude_line" in
              *:*)
                ;;
              *)
                if [ -f "$claude_line" ] && [ -x "$claude_line" ]; then
                  claude_dir=$(dirname "$claude_line")
                fi
                ;;
            esac
            ;;
        esac
      fi

      path="$home/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin"
      if [ -n "$claude_dir" ] && [ "$claude_dir" != . ]; then
        path="$claude_dir:$path"
      fi

      if [ "$purge" -eq 1 ]; then
        if ! run launchctl asuser "$uid" sudo -u "$user" -H env "HOME=$home" "PATH=$path" "$binary" uninstall --yes --purge; then
          printf '%s\n' "per-person setup failed" >&2
        fi
      else
        if ! run launchctl asuser "$uid" sudo -u "$user" -H env "HOME=$home" "PATH=$path" "$binary" uninstall --yes; then
          printf '%s\n' "per-person setup failed" >&2
        fi
      fi
    fi
  fi
fi

if [ -L "$link" ]; then
  dest=$(readlink "$link" || true)
  case "$dest" in
    "$app"|"$app"/*)
      run rm "$link"
      ;;
  esac
fi

run rm -rf "$app"
run pkgutil --forget dev.wame.pkg || true
exit 0
