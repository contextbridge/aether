# Changelog

All notable changes to this project will be documented in this file.

## [0.11.1](https://github.com/contextbridge/aether/compare/aether-llm-v0.11.0...aether-llm-v0.11.1) - 2027-01-02

### Added

- add xAI API key and Grok Build subscription support ([#821](https://github.com/contextbridge/aether/pull/821))

## [0.11.0](https://github.com/contextbridge/aether/compare/aether-llm-v0.10.17...aether-llm-v0.11.0) - 2027-01-01

### Other

- *(acp)* [**breaking**] simplify session handling and remove remote hosting ([#815](https://github.com/contextbridge/aether/pull/815))

## [0.10.17](https://github.com/contextbridge/aether/compare/aether-llm-v0.10.16...aether-llm-v0.10.17) - 2026-12-22

### Added

- *(llm)* support named Bedrock Runtime projects ([#802](https://github.com/contextbridge/aether/pull/802))

## [0.10.16](https://github.com/contextbridge/aether/compare/aether-llm-v0.10.15...aether-llm-v0.10.16) - 2026-12-22

### Other

- *(llm)* refresh model catalog from models.dev ([#798](https://github.com/contextbridge/aether/pull/798))

## [0.10.15](https://github.com/contextbridge/aether/compare/aether-llm-v0.10.14...aether-llm-v0.10.15) - 2026-12-21

### Added

- *(llm)* add Vertex AI provider for Gemini 4 ([#792](https://github.com/contextbridge/aether/pull/792))

## [0.10.14](https://github.com/contextbridge/aether/compare/aether-llm-v0.10.13...aether-llm-v0.10.14) - 2026-12-20

### Fixed

- *(llm)* complete empty Claude tool inputs as JSON objects ([#789](https://github.com/contextbridge/aether/pull/789))

### Other

- *(build)* reduce Rust debug info and integration test linking ([#787](https://github.com/contextbridge/aether/pull/787))

## [0.10.13](https://github.com/contextbridge/aether/compare/aether-llm-v0.10.12...aether-llm-v0.10.13) - 2026-12-16

### Other

- update Cargo.toml dependencies

## [0.10.12](https://github.com/contextbridge/aether/compare/aether-llm-v0.10.11...aether-llm-v0.10.12) - 2026-12-14

### Fixed

- treat provider model lists as a single allowlist ([#764](https://github.com/contextbridge/aether/pull/764))

## [0.10.11](https://github.com/contextbridge/aether/compare/aether-llm-v0.10.10...aether-llm-v0.10.11) - 2026-12-14

### Fixed

- *(llm)* route US Bedrock GPT-6.3 profiles through Responses ([#762](https://github.com/contextbridge/aether/pull/762))

## [0.10.10](https://github.com/contextbridge/aether/compare/aether-llm-v0.10.9...aether-llm-v0.10.10) - 2026-12-14

### Added

- restrict available models per provider in Aether settings ([#760](https://github.com/contextbridge/aether/pull/760))

### Other

- Update models ([#758](https://github.com/contextbridge/aether/pull/758))

## [0.10.9](https://github.com/contextbridge/aether/compare/aether-llm-v0.10.8...aether-llm-v0.10.9) - 2026-12-14

### Added

- *(cli)* clarify credential checks and onboard OpenAI and Anthropic compatible endpoints ([#753](https://github.com/contextbridge/aether/pull/753))

## [0.10.8](https://github.com/contextbridge/aether/compare/aether-llm-v0.10.7...aether-llm-v0.10.8) - 2026-12-11

### Added

- let models read images through read_file and MCP tool results ([#747](https://github.com/contextbridge/aether/pull/747))

## [0.10.7](https://github.com/contextbridge/aether/compare/aether-llm-v0.10.6...aether-llm-v0.10.7) - 2026-12-11

### Added

- *(llm)* update models and add gpt-6.3-astra to codex provider ([#744](https://github.com/contextbridge/aether/pull/744))

## [0.10.6](https://github.com/contextbridge/aether/compare/aether-llm-v0.10.5...aether-llm-v0.10.6) - 2026-12-11

### Fixed

- wait for MCP discovery and keep tools stable within a turn ([#741](https://github.com/contextbridge/aether/pull/741))

## [0.10.5](https://github.com/contextbridge/aether/compare/aether-llm-v0.10.4...aether-llm-v0.10.5) - 2026-12-09

### Fixed

- *(llm)* retry capacity_exceeded responses failures ([#735](https://github.com/contextbridge/aether/pull/735))

## [0.10.4](https://github.com/contextbridge/aether/compare/aether-llm-v0.10.3...aether-llm-v0.10.4) - 2026-12-05

### Other

- update Cargo.toml dependencies

## [0.10.3](https://github.com/contextbridge/aether/compare/aether-llm-v0.10.2...aether-llm-v0.10.3) - 2026-12-01

### Added

- *(llm)* send Responses turns over WebSocket for OpenAI and Codex ([#702](https://github.com/contextbridge/aether/pull/702))

### Fixed

- *(llm)* raise Codex GPT-6 context defaults to 500k ([#701](https://github.com/contextbridge/aether/pull/701))
- *(llm)* emit stream usage at most once per call ([#698](https://github.com/contextbridge/aether/pull/698))
- *(llm)* support Gemini tool calls over chat completions ([#696](https://github.com/contextbridge/aether/pull/696))

## [0.10.2](https://github.com/contextbridge/aether/compare/aether-llm-v0.10.1...aether-llm-v0.10.2) - 2026-11-23

### Other

- Update models ([#685](https://github.com/contextbridge/aether/pull/685))

## [0.10.1](https://github.com/contextbridge/aether/compare/aether-llm-v0.10.0...aether-llm-v0.10.1) - 2026-11-23

### Fixed

- *(llm)* keep responses system prompts in the cacheable prefix ([#682](https://github.com/contextbridge/aether/pull/682))

## [0.10.0](https://github.com/contextbridge/aether/compare/aether-llm-v0.9.19...aether-llm-v0.10.0) - 2026-11-17

### Added

- *(llm)* add gpt-6.2 sol and astra to codex provider ([#677](https://github.com/contextbridge/aether/pull/677))

### Fixed

- *(llm)* route codex prompt cache by session ([#653](https://github.com/contextbridge/aether/pull/653))

### Other

- [**breaking**] rename Wisp to Foxfire and extract it to a separate repo, standardize ACP reporting ([#674](https://github.com/contextbridge/aether/pull/674))
- *(llm)* bump codex client version to 0.167.1 ([#661](https://github.com/contextbridge/aether/pull/661))
- Update models ([#655](https://github.com/contextbridge/aether/pull/655))
- replace hand-rolled code with existing dependencies ([#652](https://github.com/contextbridge/aether/pull/652))

## [0.9.19](https://github.com/contextbridge/aether/compare/aether-llm-v0.9.18...aether-llm-v0.9.19) - 2026-11-03

### Added

- add gpt-6.1-terra to codex subscription models ([#642](https://github.com/contextbridge/aether/pull/642))
- ACP native subagents ([#627](https://github.com/contextbridge/aether/pull/627))

### Other

- Update models ([#638](https://github.com/contextbridge/aether/pull/638))
- Update models ([#628](https://github.com/contextbridge/aether/pull/628))

## [0.9.18](https://github.com/contextbridge/aether/compare/aether-llm-v0.9.17...aether-llm-v0.9.18) - 2026-10-20

### Fixed

- *(llm)* send adaptive thinking to Claude and replay reasoning in order ([#622](https://github.com/contextbridge/aether/pull/622))

## [0.9.17](https://github.com/contextbridge/aether/compare/aether-llm-v0.9.16...aether-llm-v0.9.17) - 2026-10-20

### Fixed

- *(aether-telemetry)* mark cache token reporting as inclusive for PostHog ([#613](https://github.com/contextbridge/aether/pull/613))

## [0.9.16](https://github.com/contextbridge/aether/compare/aether-llm-v0.9.15...aether-llm-v0.9.16) - 2026-10-19

### Other

- updated the following local packages: aether-utils, aether-auth, aether-llm-codegen

## [0.9.15](https://github.com/contextbridge/aether/compare/aether-llm-v0.9.14...aether-llm-v0.9.15) - 2026-10-19

### Fixed

- share provider connections and credentials across agents ([#607](https://github.com/contextbridge/aether/pull/607))

### Other

- Update models ([#608](https://github.com/contextbridge/aether/pull/608))
- Cut lines of code  ([#606](https://github.com/contextbridge/aether/pull/606))
- Assorted cleanups  ([#601](https://github.com/contextbridge/aether/pull/601))

## [0.9.14](https://github.com/contextbridge/aether/compare/aether-llm-v0.9.13...aether-llm-v0.9.14) - 2026-10-12

### Added

- Support sigv4 auth mechanism for MCP servers. ([#597](https://github.com/contextbridge/aether/pull/597))

### Other

- Update models ([#594](https://github.com/contextbridge/aether/pull/594))

## [0.9.13](https://github.com/contextbridge/aether/compare/aether-llm-v0.9.12...aether-llm-v0.9.13) - 2026-10-10

### Fixed

- Provider stream stalls hangs the agent loop ([#590](https://github.com/contextbridge/aether/pull/590))

### Other

- *(deps)* bump rust-toolchain from 1.98 to 1.99 in the rust-toolchain-minor-patch group across 1 directory ([#576](https://github.com/contextbridge/aether/pull/576))

## [0.9.12](https://github.com/contextbridge/aether/compare/aether-llm-v0.9.11...aether-llm-v0.9.12) - 2026-10-08

### Fixed

- *(llm)* finalize responses streams at terminal events ([#584](https://github.com/contextbridge/aether/pull/584))

### Other

- unify LLM provider stream assembly ([#583](https://github.com/contextbridge/aether/pull/583))

## [0.9.11](https://github.com/contextbridge/aether/compare/aether-llm-v0.9.10...aether-llm-v0.9.11) - 2026-10-05

### Other

- Update models ([#570](https://github.com/contextbridge/aether/pull/570))

## [0.9.10](https://github.com/contextbridge/aether/compare/aether-llm-v0.9.9...aether-llm-v0.9.10) - 2026-10-03

### Other

- updated the following local packages: aether-utils, aether-llm-codegen

## [0.9.9](https://github.com/contextbridge/aether/compare/aether-llm-v0.9.8...aether-llm-v0.9.9) - 2026-10-01

### Added

- add gpt-6.1-sol to codex subscription models ([#548](https://github.com/contextbridge/aether/pull/548))

### Fixed

- support bedrock gpt-6.1-sol routing and clean up dependencies ([#553](https://github.com/contextbridge/aether/pull/553))
- enable codex parallel tool calls through typed request policy ([#550](https://github.com/contextbridge/aether/pull/550))

### Other

- Update models ([#552](https://github.com/contextbridge/aether/pull/552))
- Update models ([#547](https://github.com/contextbridge/aether/pull/547))

## [0.9.8](https://github.com/contextbridge/aether/compare/aether-llm-v0.9.7...aether-llm-v0.9.8) - 2026-09-28

### Other

- Update models ([#534](https://github.com/contextbridge/aether/pull/534))

## [0.9.7](https://github.com/contextbridge/aether/compare/aether-llm-v0.9.6...aether-llm-v0.9.7) - 2026-09-27

### Other

- updated the following local packages: aether-utils, aether-llm-codegen

## [0.9.6](https://github.com/contextbridge/aether/compare/aether-llm-v0.9.5...aether-llm-v0.9.6) - 2026-09-24

### Fixed

- route Bedrock US GPT-6 profiles through Runtime Responses ([#517](https://github.com/contextbridge/aether/pull/517))

## [0.9.5](https://github.com/contextbridge/aether/compare/aether-llm-v0.9.4...aether-llm-v0.9.5) - 2026-09-23

### Added

- *(llm)* add Xiaomi provider ([#505](https://github.com/contextbridge/aether/pull/505))
- add Codex GPT-6 subscription models ([#513](https://github.com/contextbridge/aether/pull/513))

### Other

- *(deps)* bump async-openai from 0.41.3 to 0.42.0 ([#510](https://github.com/contextbridge/aether/pull/510))

## [0.9.4](https://github.com/contextbridge/aether/compare/aether-llm-v0.9.3...aether-llm-v0.9.4) - 2026-09-21

### Other

- Update models ([#498](https://github.com/contextbridge/aether/pull/498))

## [0.9.3](https://github.com/contextbridge/aether/compare/aether-llm-v0.9.2...aether-llm-v0.9.3) - 2026-09-20

### Other

- updated the following local packages: aether-auth, aether-utils, aether-llm-codegen

## [0.9.2](https://github.com/contextbridge/aether/compare/aether-llm-v0.9.1...aether-llm-v0.9.2) - 2026-09-16

### Added

- support explicitly disabling model reasoning ([#477](https://github.com/contextbridge/aether/pull/477))

## [0.9.1](https://github.com/contextbridge/aether/compare/aether-llm-v0.9.0...aether-llm-v0.9.1) - 2026-09-14

### Other

- Update models ([#462](https://github.com/contextbridge/aether/pull/462))

## [0.9.0](https://github.com/contextbridge/aether/compare/aether-llm-v0.8.3...aether-llm-v0.9.0) - 2026-09-14

### Added

- [**breaking**] Migrate to ACP 2.0 ([#460](https://github.com/contextbridge/aether/pull/460))

## [0.8.3](https://github.com/contextbridge/aether/compare/aether-llm-v0.8.2...aether-llm-v0.8.3) - 2026-09-11

### Added

- Add additional cumulative cost components for sessions ([#448](https://github.com/contextbridge/aether/pull/448))

## [0.8.2](https://github.com/contextbridge/aether/compare/aether-llm-v0.8.1...aether-llm-v0.8.2) - 2026-09-09

### Fixed

- *(llm)* retry on rate limits hidden behind json parse errors ([#440](https://github.com/contextbridge/aether/pull/440)) ([#442](https://github.com/contextbridge/aether/pull/442))

### Other

- scheduled code-cleanup ([#443](https://github.com/contextbridge/aether/pull/443))
- Update models ([#437](https://github.com/contextbridge/aether/pull/437))
- *(llm)* Bump codex client version for codex provider
- *(llm)* Add astra to codex provider and update context window sizes
- Update models ([#425](https://github.com/contextbridge/aether/pull/425))

## [0.8.1](https://github.com/contextbridge/aether/compare/aether-llm-v0.8.0...aether-llm-v0.8.1) - 2026-09-04

### Other

- Bedrock Responses response.failed events with server errors are not retried ([#410](https://github.com/contextbridge/aether/pull/410))

## [0.8.0](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.31...aether-llm-v0.8.0) - 2026-09-03

### Added

- *(aether-cli)* [**breaking**] add session usage and cost tracking ([#405](https://github.com/contextbridge/aether/pull/405))

### Fixed

- *(llm)* propagate prompt cache affinity to supported providers ([#414](https://github.com/contextbridge/aether/pull/414))

### Other

- Include prompt and agent identity in traces ([#411](https://github.com/contextbridge/aether/pull/411))
- Update models ([#407](https://github.com/contextbridge/aether/pull/407))
- Update models ([#396](https://github.com/contextbridge/aether/pull/396))

## [0.7.31](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.30...aether-llm-v0.7.31) - 2026-08-31

### Other

- Update models ([#392](https://github.com/contextbridge/aether/pull/392))

## [0.7.30](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.29...aether-llm-v0.7.30) - 2026-08-27

### Other

- *(deps)* bump rust-toolchain from 1.97 to 1.98 in the rust-toolchain-minor-patch group ([#379](https://github.com/contextbridge/aether/pull/379))
- Update models ([#377](https://github.com/contextbridge/aether/pull/377))

## [0.7.29](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.28...aether-llm-v0.7.29) - 2026-08-22

### Other

- updated the following local packages: aether-utils, aether-llm-codegen

## [0.7.28](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.27...aether-llm-v0.7.28) - 2026-08-20

### Other

- update Cargo.toml dependencies

## [0.7.27](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.26...aether-llm-v0.7.27) - 2026-08-19

### Added

- *(mcp)* support Client ID Metadata Documents ([#348](https://github.com/contextbridge/aether/pull/348))

### Other

- Update models ([#363](https://github.com/contextbridge/aether/pull/363))
- Update models ([#359](https://github.com/contextbridge/aether/pull/359))
- Update models ([#349](https://github.com/contextbridge/aether/pull/349))
- Refactor/credential storage ([#345](https://github.com/contextbridge/aether/pull/345))
- cleanup warnings
- Update models ([#336](https://github.com/contextbridge/aether/pull/336))

## [0.7.26](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.25...aether-llm-v0.7.26) - 2026-08-04

### Other

- Update models ([#324](https://github.com/contextbridge/aether/pull/324))
- Update models ([#319](https://github.com/contextbridge/aether/pull/319))

## [0.7.25](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.24...aether-llm-v0.7.25) - 2026-07-28

### Fixed

- *(aether-telemetry)* Include reasoning tokens and pricing information ([#301](https://github.com/contextbridge/aether/pull/301))

## [0.7.24](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.23...aether-llm-v0.7.24) - 2026-07-28

### Other

- updated the following local packages: aether-auth

## [0.7.23](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.22...aether-llm-v0.7.23) - 2026-07-27

### Added

- *(llm)* Add support for bedrock mantle models ([#293](https://github.com/contextbridge/aether/pull/293))

### Fixed

- Set cache key based on prompt contents. ([#279](https://github.com/contextbridge/aether/pull/279))

### Other

- Update models ([#292](https://github.com/contextbridge/aether/pull/292))
- scheduled code-cleanup ([#276](https://github.com/contextbridge/aether/pull/276))

## [0.7.22](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.21...aether-llm-v0.7.22) - 2026-07-20

### Other

- Update models ([#261](https://github.com/contextbridge/aether/pull/261))

## [0.7.21](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.20...aether-llm-v0.7.21) - 2026-07-20

### Added

- add Microsoft Foundry and Fireworks providers ([#234](https://github.com/contextbridge/aether/pull/234))

### Fixed

- keep agent sessions responsive during in-flight work ([#235](https://github.com/contextbridge/aether/pull/235))

### Other

- update llm models for kimi k3 ([#251](https://github.com/contextbridge/aether/pull/251))

## [0.7.20](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.19...aether-llm-v0.7.20) - 2026-07-13

### Other

- reduce development compile costs ([#231](https://github.com/contextbridge/aether/pull/231))

## [0.7.19](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.18...aether-llm-v0.7.19) - 2026-07-13

### Other

- Update models ([#226](https://github.com/contextbridge/aether/pull/226))

## [0.7.18](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.17...aether-llm-v0.7.18) - 2026-07-13

### Added

- *(aether-cli)* Add support for exporting genai OTEL traces ([#219](https://github.com/contextbridge/aether/pull/219))

### Fixed

- send supported Codex protocol version ([#215](https://github.com/contextbridge/aether/pull/215))

### Other

- Rename AgentMessage => AgentEvent and better organize variants ([#217](https://github.com/contextbridge/aether/pull/217))

## [0.7.17](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.16...aether-llm-v0.7.17) - 2026-07-09

### Other

- Update models ([#214](https://github.com/contextbridge/aether/pull/214))

## [0.7.16](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.15...aether-llm-v0.7.16) - 2026-06-30

### Other

- Update models ([#205](https://github.com/contextbridge/aether/pull/205))

## [0.7.15](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.14...aether-llm-v0.7.15) - 2026-06-22

### Other

- update models ([#193](https://github.com/contextbridge/aether/pull/193))

## [0.7.14](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.13...aether-llm-v0.7.14) - 2026-06-19

### Added

- *(aether-cli)* Add model settings to be able to control temperature, top p etc ([#168](https://github.com/contextbridge/aether/pull/168))

## [0.7.13](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.12...aether-llm-v0.7.13) - 2026-06-18

### Added

- Improved support for evals ([#167](https://github.com/contextbridge/aether/pull/167))

## [0.7.12](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.11...aether-llm-v0.7.12) - 2026-06-18

### Other

- update models ([#158](https://github.com/contextbridge/aether/pull/158))

## [0.7.11](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.10...aether-llm-v0.7.11) - 2026-06-13

### Other

- update models ([#153](https://github.com/contextbridge/aether/pull/153))

## [0.7.10](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.9...aether-llm-v0.7.10) - 2026-06-13

### Added

- *(aether-cli)* Allow filtering mcp tools by annotation ([#151](https://github.com/contextbridge/aether/pull/151))

### Other

- update models ([#149](https://github.com/contextbridge/aether/pull/149))
- pin deps to prevent build error ([#148](https://github.com/contextbridge/aether/pull/148))

## [0.7.9](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.8...aether-llm-v0.7.9) - 2026-06-10

### Added

- *(aether-cli)* Add evals command ([#142](https://github.com/contextbridge/aether/pull/142))

### Other

- update models ([#143](https://github.com/contextbridge/aether/pull/143))
- update models ([#135](https://github.com/contextbridge/aether/pull/135))

## [0.7.8](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.7...aether-llm-v0.7.8) - 2026-06-04

### Other

- update docs ([#122](https://github.com/contextbridge/aether/pull/122))

## [0.7.7](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.6...aether-llm-v0.7.7) - 2026-05-31

### Fixed

- *(aether-cli)* Onboarding ([#112](https://github.com/contextbridge/aether/pull/112))
- *(aether-cli)* Update system prompts and mcp server connections when switching agents ([#110](https://github.com/contextbridge/aether/pull/110))
- *(llm)* Codex provider streaming / parsing ([#108](https://github.com/contextbridge/aether/pull/108))
- *(aether-cli)* Start MCP servers concurrently to avoid blocking TUI ([#106](https://github.com/contextbridge/aether/pull/106))

## [0.7.6](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.5...aether-llm-v0.7.6) - 2026-05-21

### Other

- update models to get Gemini 3.5 flash ([#91](https://github.com/contextbridge/aether/pull/91))

## [0.7.5](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.4...aether-llm-v0.7.5) - 2026-05-18

### Other

- update Cargo.toml dependencies

## [0.7.4](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.3...aether-llm-v0.7.4) - 2026-05-16

### Fixed

- *(llm)* Use prompt caching on Bedrock models that support prompt caching ([#75](https://github.com/contextbridge/aether/pull/75))

### Other

- *(llm-codegen)* Cleanup string munging and use quote crate ([#77](https://github.com/contextbridge/aether/pull/77))

## [0.7.3](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.2...aether-llm-v0.7.3) - 2026-05-15

### Fixed

- *(mcp)* populate token_received_at in MCP credential store to enable rmcp refresh ([#72](https://github.com/contextbridge/aether/pull/72))

## [0.7.2](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.1...aether-llm-v0.7.2) - 2026-05-15

### Fixed

- *(llm)* Refresh Codex auth tokens ([#59](https://github.com/contextbridge/aether/pull/59))

## [0.7.1](https://github.com/contextbridge/aether/compare/aether-llm-v0.7.0...aether-llm-v0.7.1) - 2026-05-14

### Fixed

- *(llm)* When bedrock provider is requested to have no auth (e.g. for a proxy), construct the bedrock client with no credentials

## [0.7.0](https://github.com/contextbridge/aether/compare/aether-llm-v0.6.0...aether-llm-v0.7.0) - 2026-05-14

### Fixed

- *(aether-core)* Give users escape hatch to set custom context window limit and set provider urls disable auth (useful for bedrock sigv4 proxy)

## [0.6.0](https://github.com/contextbridge/aether/compare/aether-llm-v0.5.0...aether-llm-v0.6.0) - 2026-05-13

### Added

- *(llm)* Support bedrock inferance profile arns in model strings

## [0.5.0](https://github.com/contextbridge/aether/compare/aether-llm-v0.4.0...aether-llm-v0.5.0) - 2026-05-13

### Other

- *(keyring)* Add aether-keyring crate, extract OAuthCredentialStorage, and make creds store lazily initialized
- *(llm)* Updatem models and async openai
- *(llm)* Update models

## [0.4.0](https://github.com/contextbridge/aether/compare/aether-llm-v0.3.0...aether-llm-v0.4.0) - 2026-05-12

### Fixed

- *(llm)* Retry llm calls on more retryable failures for bedrock, codex and openai compatible providers

## [0.3.0](https://github.com/contextbridge/aether/compare/aether-llm-v0.2.7...aether-llm-v0.3.0) - 2026-05-08

### Other

- *(workspace)* Upgrade deps and to keyring 4.x

## [0.2.7](https://github.com/contextbridge/aether/compare/aether-llm-v0.2.6...aether-llm-v0.2.7) - 2026-05-05

### Other

- port to contextbridge org

## [0.2.6](https://github.com/contextbridge/aether/compare/aether-llm-v0.2.5...aether-llm-v0.2.6) - 2026-05-03

### Fixed

- *(llm)* Set codex context window limit for gpt to 272k subscription limit

### Other

- *(aether-evals)* Simplify aether-evals to rely on normal rust tests and cargo next test

## [0.2.5](https://github.com/contextbridge/aether/compare/aether-llm-v0.2.4...aether-llm-v0.2.5) - 2026-04-29

### Fixed

- *(aether-cli)* Auto retry on llm errors

## [aether-llm-v0.2.4] - 2026-04-27
