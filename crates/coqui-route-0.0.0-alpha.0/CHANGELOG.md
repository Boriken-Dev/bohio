# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- `Route` and `Judge`, the two traits a kind of routing implements, with `Plain` and `Standing`.
- `decide`, `rank` and `attempt` over a `Table`, with the reason of every route that was passed over.
- The strategies `priority`, `headroom`, `round_robin` (with weights) and `least_recent`, in a list.
- `Memory`, what is remembered between decisions, which can be kept and restored.
