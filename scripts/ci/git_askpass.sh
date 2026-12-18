#!/bin/sh
case "$1" in
  *Username*|*username*) printf '%s\n' "${GIT_USERNAME:-cnb}" ;;
  *Password*|*password*) printf '%s\n' "${GIT_PASSWORD:?GIT_PASSWORD is not set}" ;;
  *) exit 1 ;;
esac
