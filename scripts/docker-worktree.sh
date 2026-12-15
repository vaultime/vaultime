# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later
# shellcheck shell=bash

# Sourced by the Docker scripts. What one worktree keeps in Docker carries
# its name, so two worktrees never hand each other a build: their build
# folders sit at one path in the containers, and cargo takes a build for
# current by the times of the files, which say nothing across worktrees.
# Each script runs the image it built by its id, as another worktree may
# tag the shared name anew meanwhile.
#
# The volumes of a worktree that is gone stay behind. List them with
#   docker volume ls --filter name=vaultime-
# and remove one with docker volume rm <name>. Before this, every worktree
# shared vaultime-linux-target, vaultime-linux-bundle-target,
# vaultime-android-target and vaultime-android-kept, which can go too.

# Prints the name of the worktree at path $1: a short hash of its folder.
worktree_tag() {
  git -C "$1" rev-parse --show-toplevel | tr -d '\n' | git hash-object --stdin | cut -c1-12
}
