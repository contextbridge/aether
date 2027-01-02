# Changelog

All notable changes to this project will be documented in this file.

## [0.9.1](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.9.0...aether-mcp-utils-v0.9.1) - 2027-01-02

### Other

- updated the following local packages: aether-auth

## [0.9.0](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.8.6...aether-mcp-utils-v0.9.0) - 2027-01-01

### Other

- *(acp)* [**breaking**] simplify session handling and remove remote hosting ([#815](https://github.com/contextbridge/aether/pull/815))

## [0.8.6](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.8.5...aether-mcp-utils-v0.8.6) - 2026-12-20

### Fixed

- *(agent-core)* keep fully deferred MCP servers off the first prompt path ([#785](https://github.com/contextbridge/aether/pull/785))

### Other

- *(build)* reduce Rust debug info and integration test linking ([#787](https://github.com/contextbridge/aether/pull/787))

## [0.8.5](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.8.4...aether-mcp-utils-v0.8.5) - 2026-12-16

### Other

- update Cargo.toml dependencies

## [0.8.4](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.8.3...aether-mcp-utils-v0.8.4) - 2026-12-16

### Fixed

- *(mcp-utils)* allow sign-in after OAuth client rejection ([#777](https://github.com/contextbridge/aether/pull/777))

## [0.8.3](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.8.2...aether-mcp-utils-v0.8.3) - 2026-12-11

### Added

- let models read images through read_file and MCP tool results ([#747](https://github.com/contextbridge/aether/pull/747))

## [0.8.2](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.8.1...aether-mcp-utils-v0.8.2) - 2026-12-05

### Other

- update Cargo.toml dependencies

## [0.8.1](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.8.0...aether-mcp-utils-v0.8.1) - 2026-12-01

### Added

- mcp over acp, live tool list updates and auth challenges ([#708](https://github.com/contextbridge/aether/pull/708))
- serve and load skills through the MCP skills extension ([#705](https://github.com/contextbridge/aether/pull/705))
- *(acp)* report MCP tool kinds live and on replay ([#699](https://github.com/contextbridge/aether/pull/699))

### Fixed

- *(mcp)* preserve the prompt prefix during reconnects ([#718](https://github.com/contextbridge/aether/pull/718))

## [0.8.0](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.7.17...aether-mcp-utils-v0.8.0) - 2026-11-17

### Other

- [**breaking**] rename Wisp to Foxfire and extract it to a separate repo, standardize ACP reporting ([#674](https://github.com/contextbridge/aether/pull/674))
- replace hand-rolled code with existing dependencies ([#652](https://github.com/contextbridge/aether/pull/652))
- *(deps)* [**breaking**] upgrade rmcp to 3.8 and agent-client-protocol to 5.0 ([#648](https://github.com/contextbridge/aether/pull/648))

## [0.7.17](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.7.16...aether-mcp-utils-v0.7.17) - 2026-11-03

### Other

- updated the following local packages: aether-utils, aether-auth

## [0.7.16](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.7.15...aether-mcp-utils-v0.7.16) - 2026-10-19

### Other

- updated the following local packages: aether-utils, aether-auth

## [0.7.15](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.7.14...aether-mcp-utils-v0.7.15) - 2026-10-19

### Other

- Cut lines of code  ([#606](https://github.com/contextbridge/aether/pull/606))
- *(deps)* bump sse-stream from 0.2.6 to 0.3.0 ([#603](https://github.com/contextbridge/aether/pull/603))
- Assorted cleanups  ([#601](https://github.com/contextbridge/aether/pull/601))

## [0.7.14](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.7.13...aether-mcp-utils-v0.7.14) - 2026-10-12

### Added

- Support sigv4 auth mechanism for MCP servers. ([#597](https://github.com/contextbridge/aether/pull/597))

### Other

- Simplify MCP code around Client, Server and Gateway concepts  ([#595](https://github.com/contextbridge/aether/pull/595))

## [0.7.13](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.7.12...aether-mcp-utils-v0.7.13) - 2026-10-10

### Other

- *(deps)* bump rust-toolchain from 1.98 to 1.99 in the rust-toolchain-minor-patch group across 1 directory ([#576](https://github.com/contextbridge/aether/pull/576))

## [0.7.12](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.7.11...aether-mcp-utils-v0.7.12) - 2026-10-08

### Other

- Fix flaky test ([#587](https://github.com/contextbridge/aether/pull/587))

## [0.7.11](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.7.10...aether-mcp-utils-v0.7.11) - 2026-10-05

### Fixed

- preserve configured MCP HTTP headers verbatim ([#571](https://github.com/contextbridge/aether/pull/571))

## [0.7.10](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.7.9...aether-mcp-utils-v0.7.10) - 2026-10-03

### Fixed

- ACP actor gets proper state when background tasks return  ([#559](https://github.com/contextbridge/aether/pull/559))

## [0.7.9](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.7.8...aether-mcp-utils-v0.7.9) - 2026-10-01

### Fixed

- support bedrock gpt-6.1-sol routing and clean up dependencies ([#553](https://github.com/contextbridge/aether/pull/553))

## [0.7.8](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.7.7...aether-mcp-utils-v0.7.8) - 2026-09-28

### Other

- updated the following local packages: aether-llm

## [0.7.7](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.7.6...aether-mcp-utils-v0.7.7) - 2026-09-27

### Added

- Add a browser client package that connects to an aether server over a websocket.  ([#529](https://github.com/contextbridge/aether/pull/529))

## [0.7.6](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.7.5...aether-mcp-utils-v0.7.6) - 2026-09-24

### Other

- updated the following local packages: aether-llm

## [0.7.5](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.7.4...aether-mcp-utils-v0.7.5) - 2026-09-23

### Other

- updated the following local packages: aether-llm

## [0.7.4](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.7.3...aether-mcp-utils-v0.7.4) - 2026-09-21

### Other

- updated the following local packages: aether-llm

## [0.7.3](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.7.2...aether-mcp-utils-v0.7.3) - 2026-09-20

### Other

- Extend artifact review MCP to support html artifacts with comment / annotation support ([#491](https://github.com/contextbridge/aether/pull/491))
- use upstream ACP and tokio transports ([#492](https://github.com/contextbridge/aether/pull/492))
- simplify synchronization across services ([#488](https://github.com/contextbridge/aether/pull/488))

## [0.7.2](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.7.1...aether-mcp-utils-v0.7.2) - 2026-09-16

### Fixed

- replace deprecated rmcp info aliases ([#480](https://github.com/contextbridge/aether/pull/480))

## [0.7.1](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.7.0...aether-mcp-utils-v0.7.1) - 2026-09-14

### Other

- updated the following local packages: aether-llm

## [0.7.0](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.6.3...aether-mcp-utils-v0.7.0) - 2026-09-14

### Added

- [**breaking**] Migrate to ACP 2.0 ([#460](https://github.com/contextbridge/aether/pull/460))

## [0.6.3](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.6.2...aether-mcp-utils-v0.6.3) - 2026-09-11

### Fixed

- allow empty test router with rmcp 3.3 ([#449](https://github.com/contextbridge/aether/pull/449))

## [0.6.2](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.6.1...aether-mcp-utils-v0.6.2) - 2026-09-09

### Other

- updated the following local packages: aether-llm

## [0.6.1](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.6.0...aether-mcp-utils-v0.6.1) - 2026-09-04

### Other

- updated the following local packages: aether-llm

## [0.6.0](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.36...aether-mcp-utils-v0.6.0) - 2026-09-03

### Added

- *(aether-cli)* [**breaking**] add session usage and cost tracking ([#405](https://github.com/contextbridge/aether/pull/405))

## [0.5.36](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.35...aether-mcp-utils-v0.5.36) - 2026-08-31

### Other

- scheduled code-cleanup ([#393](https://github.com/contextbridge/aether/pull/393))

## [0.5.35](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.34...aether-mcp-utils-v0.5.35) - 2026-08-27

### Other

- *(deps)* bump rust-toolchain from 1.97 to 1.98 in the rust-toolchain-minor-patch group ([#379](https://github.com/contextbridge/aether/pull/379))
- Use new acp type for context usage, use rmcp's list_all methods and use acp native elicitation ([#376](https://github.com/contextbridge/aether/pull/376))

## [0.5.34](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.33...aether-mcp-utils-v0.5.34) - 2026-08-22

### Other

- updated the following local packages: aether-utils, aether-llm

## [0.5.33](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.32...aether-mcp-utils-v0.5.33) - 2026-08-20

### Other

- fix Clippy error by boxing enum

## [0.5.32](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.31...aether-mcp-utils-v0.5.32) - 2026-08-19

### Added

- Deferred (proxied) tools can now be composed via the Bash tool  ([#360](https://github.com/contextbridge/aether/pull/360))
- *(mcp)* support Client ID Metadata Documents ([#348](https://github.com/contextbridge/aether/pull/348))
- Allow proxying tools within a MCP server ([#341](https://github.com/contextbridge/aether/pull/341))
- *(mcp-servers)* Bash and Sub-agents can now be run in foreground or background by main agent ([#340](https://github.com/contextbridge/aether/pull/340))
- Support MCP tasks  ([#339](https://github.com/contextbridge/aether/pull/339))

### Fixed

- *(mcp)* classify OAuth challenges accurately ([#347](https://github.com/contextbridge/aether/pull/347))

### Other

- *(deps)* bump agent-client-protocol from 0.14.0 to 2.0.0 ([#285](https://github.com/contextbridge/aether/pull/285))
- remove nested Cargo lockfiles ([#352](https://github.com/contextbridge/aether/pull/352))
- Upgrade to rmcp 3.1.1 and MCP tool calls now use multi round trip requests (MRTR) ([#337](https://github.com/contextbridge/aether/pull/337))
- Prefer connecting with new 7-28-2026 mcp protocol ([#332](https://github.com/contextbridge/aether/pull/332))

## [0.5.31](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.30...aether-mcp-utils-v0.5.31) - 2026-08-04

### Other

- *(deps)* bump rmcp from 1.8.0 to 3.0.0 ([#223](https://github.com/contextbridge/aether/pull/223))

## [0.5.30](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.29...aether-mcp-utils-v0.5.30) - 2026-07-28

### Other

- updated the following local packages: aether-llm

## [0.5.29](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.28...aether-mcp-utils-v0.5.29) - 2026-07-28

### Other

- updated the following local packages: aether-auth, aether-llm

## [0.5.28](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.27...aether-mcp-utils-v0.5.28) - 2026-07-27

### Other

- updated the following local packages: aether-auth, aether-llm

## [0.5.27](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.26...aether-mcp-utils-v0.5.27) - 2026-07-20

### Other

- updated the following local packages: aether-llm

## [0.5.26](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.25...aether-mcp-utils-v0.5.26) - 2026-07-20

### Added

- *(mcp)* support pre-registered OAuth clients ([#254](https://github.com/contextbridge/aether/pull/254))

### Other

- scheduled code-cleanup ([#253](https://github.com/contextbridge/aether/pull/253))

## [0.5.25](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.24...aether-mcp-utils-v0.5.25) - 2026-07-13

### Other

- reduce development compile costs ([#231](https://github.com/contextbridge/aether/pull/231))

## [0.5.24](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.23...aether-mcp-utils-v0.5.24) - 2026-07-13

### Other

- updated the following local packages: aether-llm

## [0.5.23](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.22...aether-mcp-utils-v0.5.23) - 2026-07-13

### Added

- *(aether-cli)* Add support for exporting genai OTEL traces ([#219](https://github.com/contextbridge/aether/pull/219))

## [0.5.22](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.21...aether-mcp-utils-v0.5.22) - 2026-07-09

### Other

- updated the following local packages: aether-utils, aether-llm

## [0.5.21](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.20...aether-mcp-utils-v0.5.21) - 2026-06-30

### Other

- *(mcp-servers)* Remove MCP roots functionality  ([#199](https://github.com/contextbridge/aether/pull/199))

## [0.5.20](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.19...aether-mcp-utils-v0.5.20) - 2026-06-22

### Other

- updated the following local packages: aether-llm

## [0.5.19](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.18...aether-mcp-utils-v0.5.19) - 2026-06-19

### Other

- Cleanup experimental eval APIs ([#171](https://github.com/contextbridge/aether/pull/171))

## [0.5.18](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.17...aether-mcp-utils-v0.5.18) - 2026-06-18

### Added

- Improved support for evals ([#167](https://github.com/contextbridge/aether/pull/167))

## [0.5.17](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.16...aether-mcp-utils-v0.5.17) - 2026-06-18

### Other

- Move a bunch of errors to using thiserror ([#160](https://github.com/contextbridge/aether/pull/160))

## [0.5.16](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.15...aether-mcp-utils-v0.5.16) - 2026-06-13

### Other

- updated the following local packages: aether-llm

## [0.5.15](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.14...aether-mcp-utils-v0.5.15) - 2026-06-13

### Added

- *(aether-cli)* Allow filtering mcp tools by annotation ([#151](https://github.com/contextbridge/aether/pull/151))
- *(aether-cli)* Add /move command to switch workspaces and bring your session + changes with you. ([#150](https://github.com/contextbridge/aether/pull/150))

## [0.5.14](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.13...aether-mcp-utils-v0.5.14) - 2026-06-10

### Added

- *(aether-cli)* Add evals command ([#142](https://github.com/contextbridge/aether/pull/142))

## [0.5.13](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.12...aether-mcp-utils-v0.5.13) - 2026-06-04

### Other

- update docs ([#122](https://github.com/contextbridge/aether/pull/122))

## [0.5.12](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.11...aether-mcp-utils-v0.5.12) - 2026-05-31

### Added

- Add user level settings resolution  ([#99](https://github.com/contextbridge/aether/pull/99))

### Fixed

- *(aether-cli)* Update system prompts and mcp server connections when switching agents ([#110](https://github.com/contextbridge/aether/pull/110))
- *(aether-cli)* Start MCP servers concurrently to avoid blocking TUI ([#106](https://github.com/contextbridge/aether/pull/106))

## [0.5.11](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.10...aether-mcp-utils-v0.5.11) - 2026-05-21

### Other

- updated the following local packages: aether-llm

## [0.5.10](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.9...aether-mcp-utils-v0.5.10) - 2026-05-18

### Other

- update Cargo.toml dependencies

## [0.5.9](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.8...aether-mcp-utils-v0.5.9) - 2026-05-18

### Fixed

- *(wisp)* Allow copying URLs when performing MCP auth  ([#82](https://github.com/contextbridge/aether/pull/82))

## [0.5.8](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.7...aether-mcp-utils-v0.5.8) - 2026-05-16

### Other

- updated the following local packages: aether-llm

## [0.5.7](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.6...aether-mcp-utils-v0.5.7) - 2026-05-15

### Fixed

- *(mcp)* populate token_received_at in MCP credential store to enable rmcp refresh ([#72](https://github.com/contextbridge/aether/pull/72))

## [0.5.6](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.5...aether-mcp-utils-v0.5.6) - 2026-05-15

### Fixed

- *(mcp-utils)* Pipe stdio MCP server stderr to tracing instead of inheriting, which prevnts MCP stderr showing up in terminal ([#60](https://github.com/contextbridge/aether/pull/60))

## [0.5.5](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.4...aether-mcp-utils-v0.5.5) - 2026-05-14

### Other

- updated the following local packages: aether-llm

## [0.5.4](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.3...aether-mcp-utils-v0.5.4) - 2026-05-14

### Other

- updated the following local packages: aether-llm

## [0.5.3](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.2...aether-mcp-utils-v0.5.3) - 2026-05-13

### Other

- updated the following local packages: aether-llm

## [0.5.2](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.1...aether-mcp-utils-v0.5.2) - 2026-05-13

### Other

- *(keyring)* Add aether-keyring crate, extract OAuthCredentialStorage, and make creds store lazily initialized

## [0.5.1](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.5.0...aether-mcp-utils-v0.5.1) - 2026-05-12

### Other

- update Cargo.toml dependencies

## [0.5.0](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.4.1...aether-mcp-utils-v0.5.0) - 2026-05-08

### Added

- *(aether-cli)* Render proxied MCP servers in a separate list from non-proxied MCPs in settings menu

### Fixed

- *(mcp-servers)* Allow concurrent mcp auth requests

### Other

- *(mcp-utils)* Rewrite mcp config to better use serde, schemars, and enforce 1 proxy instance

## [0.4.1](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.4.0...aether-mcp-utils-v0.4.1) - 2026-05-05

### Other

- port to contextbridge org

## [0.4.0](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.3.3...aether-mcp-utils-v0.4.0) - 2026-05-05

### Fixed

- *(mcp-utils)* Allow re-authing proxied mcps

## [0.3.3](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.3.2...aether-mcp-utils-v0.3.3) - 2026-05-03

### Added

- *(aether-cli)* Support user-level settings

### Other

- *(aether-evals)* Simplify aether-evals to rely on normal rust tests and cargo next test

## [0.3.2](https://github.com/contextbridge/aether/compare/aether-mcp-utils-v0.3.1...aether-mcp-utils-v0.3.2) - 2026-04-29

### Other

- *(mcp-utils)* Generate json schemas for RawMcpConfig

## [aether-mcp-utils-v0.3.1] - 2026-04-27
