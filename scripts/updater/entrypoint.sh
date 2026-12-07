#!/bin/sh
# Updater sidecar entrypoint (#35 live e0168488).
#
# Why root-then-drop: Compose `cap_add: [CHOWN]` with
# `user: 10003:10003` does NOT give the sidecar an effective
# CAP_CHOWN. Docker puts cap_add in the bounding set, but execve of
# a non-root process with no file capabilities clears permitted/
# effective, so the first .env temp chown to the exact operator
# EPERM'd — after the gate was set and the old container stopped.
#
# Mechanism (verified locally with setpriv, incl. under
# no_new_privs): start as root with cap_drop ALL +
# cap_add [SETUID, SETGID, CHOWN], then setpriv drops to
# 10003:10003 keeping ONLY CAP_CHOWN as inheritable+ambient.
# Ambient capabilities survive execve of a non-privileged binary
# (and child execs) even with no_new_privs set, and land in
# permitted+effective, so chown(2) to the operator works while the
# process is otherwise plain uid 10003. Root exists only for this
# exec; the sidecar itself never runs as root. Note: the bounding
# set still lists SETUID/SETGID (dropping it needs CAP_SETPCAP,
# deliberately not granted), but with inheritable+ambient = chown
# only, no file-capability binaries in the image, and no_new_privs,
# a child exec cannot turn bounding SETUID/SETGID into effective
# privilege — verified locally: reuid 0 after the drop fails.
#
# Supplementary groups from Compose group_add (the Docker socket
# gid) are preserved, minus root's gid 0 and the primary 10003.
set -eu

if [ "$#" -eq 0 ]; then
  set -- node /opt/updater/sidecar.mjs
fi

uid="$(id -u)"
if [ "$uid" = "10003" ]; then
  # Already dropped (dev run / pre-ambient Compose `user:` pin).
  # Run as-is: the orchestrator's pre-gate .env write probe refuses
  # updates if CAP_CHOWN is not actually effective, instead of
  # discovering EPERM after the gate.
  exec "$@"
fi
if [ "$uid" != "0" ]; then
  echo "updater entrypoint: refusing to run as uid $uid (want root-to-drop or 10003)" >&2
  exit 1
fi

groups=""
for g in $(id -G); do
  case "$g" in
    0|10003) ;;
    *) groups="${groups:+$groups,}$g" ;;
  esac
done
if [ -n "$groups" ]; then
  group_args="--groups=$groups"
else
  group_args="--clear-groups"
fi

# shellcheck disable=SC2086 # group_args is one controlled flag
exec setpriv \
  --reuid=10003 --regid=10003 $group_args \
  --inh-caps=+chown --ambient-caps=+chown \
  --nnp \
  "$@"
