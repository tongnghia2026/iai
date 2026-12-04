#!/bin/sh
# Refuses a Mac build that needs a library the user's Mac does not have.
#
#   .github/scripts/check_mac_links.sh <file> [<file>...]
#
# A Mac build runner carries Homebrew, and a -sys crate that finds a library
# there links against it: the program then names /opt/homebrew/... and, on a
# Mac without it, macOS kills it as it starts ("Library missing"). That is how
# build-36 shipped (4 December 2026, lcms2). Only what every Mac has is
# allowed: the system's own libraries and frameworks, and files the app
# carries itself (@rpath, @executable_path, @loader_path).
set -eu

bad=0
for file in "$@"; do
    own="$(otool -D "$file" | tail -n +2)"
    for lib in $(otool -L "$file" | tail -n +2 | awk '{print $1}'); do
        [ -n "$own" ] && [ "$lib" = "$own" ] && continue
        case "$lib" in
            /usr/lib/* | /System/Library/* | @rpath/* | @executable_path/* | @loader_path/*) ;;
            *)
                echo "$file needs $lib, which a user's Mac does not have: build it into the program (a -sys crate's \"static\" feature)" >&2
                bad=1
                ;;
        esac
    done
done
exit "$bad"
