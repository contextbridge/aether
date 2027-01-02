# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.24](https://github.com/contextbridge/aether/compare/aether-auth-v0.1.23...aether-auth-v0.1.24) - 2027-01-02

### Added

- add xAI API key and Grok Build subscription support ([#821](https://github.com/contextbridge/aether/pull/821))

## [0.1.23](https://github.com/contextbridge/aether/compare/aether-auth-v0.1.22...aether-auth-v0.1.23) - 2026-12-01

### Other

- updated the following local packages: aether-utils

## [0.1.22](https://github.com/contextbridge/aether/compare/aether-auth-v0.1.21...aether-auth-v0.1.22) - 2026-11-17

### Other

- updated the following local packages: aether-utils

## [0.1.21](https://github.com/contextbridge/aether/compare/aether-auth-v0.1.20...aether-auth-v0.1.21) - 2026-11-03

### Other

- updated the following local packages: aether-utils

## [0.1.20](https://github.com/contextbridge/aether/compare/aether-auth-v0.1.19...aether-auth-v0.1.20) - 2026-10-19

### Other

- updated the following local packages: aether-utils

## [0.1.19](https://github.com/contextbridge/aether/compare/aether-auth-v0.1.18...aether-auth-v0.1.19) - 2026-10-19

### Fixed

- share provider connections and credentials across agents ([#607](https://github.com/contextbridge/aether/pull/607))

### Other

- Cut lines of code  ([#606](https://github.com/contextbridge/aether/pull/606))
- Assorted cleanups  ([#601](https://github.com/contextbridge/aether/pull/601))

## [0.1.18](https://github.com/contextbridge/aether/compare/aether-auth-v0.1.17...aether-auth-v0.1.18) - 2026-10-12

### Added

- Support sigv4 auth mechanism for MCP servers. ([#597](https://github.com/contextbridge/aether/pull/597))

## [0.1.17](https://github.com/contextbridge/aether/compare/aether-auth-v0.1.16...aether-auth-v0.1.17) - 2026-10-08

### Other

- update Cargo.toml dependencies

## [0.1.16](https://github.com/contextbridge/aether/compare/aether-auth-v0.1.15...aether-auth-v0.1.16) - 2026-09-20

### Other

- update Cargo.toml dependencies

## [0.1.15](https://github.com/contextbridge/aether/compare/aether-auth-v0.1.14...aether-auth-v0.1.15) - 2026-09-16

### Other

- update Cargo.toml dependencies

## [0.1.14](https://github.com/contextbridge/aether/compare/aether-auth-v0.1.13...aether-auth-v0.1.14) - 2026-09-11

### Other

- update Cargo.toml dependencies

## [0.1.13](https://github.com/contextbridge/aether/compare/aether-auth-v0.1.12...aether-auth-v0.1.13) - 2026-08-27

### Fixed

- *(auth)* reconnect stale keyring sessions ([#385](https://github.com/contextbridge/aether/pull/385))

## [0.1.12](https://github.com/contextbridge/aether/compare/aether-auth-v0.1.11...aether-auth-v0.1.12) - 2026-08-19

### Added

- *(mcp)* support Client ID Metadata Documents ([#348](https://github.com/contextbridge/aether/pull/348))

### Other

- Refactor/credential storage ([#345](https://github.com/contextbridge/aether/pull/345))

## [0.1.11](https://github.com/contextbridge/aether/compare/aether-auth-v0.1.10...aether-auth-v0.1.11) - 2026-08-04

### Other

- *(deps)* bump rmcp from 1.8.0 to 3.0.0 ([#223](https://github.com/contextbridge/aether/pull/223))

## [0.1.10](https://github.com/contextbridge/aether/compare/aether-auth-v0.1.9...aether-auth-v0.1.10) - 2026-07-28

### Other

- Seepdup tests ([#294](https://github.com/contextbridge/aether/pull/294))

## [0.1.9](https://github.com/contextbridge/aether/compare/aether-auth-v0.1.8...aether-auth-v0.1.9) - 2026-07-27

### Other

- update Cargo.toml dependencies

## [0.1.8](https://github.com/contextbridge/aether/compare/aether-auth-v0.1.7...aether-auth-v0.1.8) - 2026-07-20

### Added

- *(mcp)* support pre-registered OAuth clients ([#254](https://github.com/contextbridge/aether/pull/254))

### Other

- scheduled code-cleanup ([#253](https://github.com/contextbridge/aether/pull/253))

## [0.1.7](https://github.com/contextbridge/aether/compare/aether-auth-v0.1.6...aether-auth-v0.1.7) - 2026-07-13

### Other

- reduce development compile costs ([#231](https://github.com/contextbridge/aether/pull/231))

## [0.1.6](https://github.com/contextbridge/aether/compare/aether-auth-v0.1.5...aether-auth-v0.1.6) - 2026-06-10

### Other

- update Cargo.toml dependencies

## [0.1.5](https://github.com/contextbridge/aether/compare/aether-auth-v0.1.4...aether-auth-v0.1.5) - 2026-06-04

### Added

- *(aether-cli)* Support encrypted file store for oauth for users that do not want full keyring ([#124](https://github.com/contextbridge/aether/pull/124))

## [0.1.4](https://github.com/contextbridge/aether/compare/aether-auth-v0.1.3...aether-auth-v0.1.4) - 2026-05-31

### Other

- update Cargo.toml dependencies

## [0.1.3](https://github.com/contextbridge/aether/compare/aether-auth-v0.1.2...aether-auth-v0.1.3) - 2026-05-18

### Other

- update Cargo.toml dependencies

## [0.1.2](https://github.com/contextbridge/aether/compare/aether-auth-v0.1.1...aether-auth-v0.1.2) - 2026-05-15

### Fixed

- *(mcp)* populate token_received_at in MCP credential store to enable rmcp refresh ([#72](https://github.com/contextbridge/aether/pull/72))

## [0.1.1](https://github.com/contextbridge/aether/compare/aether-auth-v0.1.0...aether-auth-v0.1.1) - 2026-05-15

### Fixed

- *(llm)* Refresh Codex auth tokens ([#59](https://github.com/contextbridge/aether/pull/59))
- *(aether-auth)* Do not overwrite refresh tokens with None if we already have a refresh token stored ([#55](https://github.com/contextbridge/aether/pull/55))
