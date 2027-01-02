# Changelog

All notable changes to this project will be documented in this file.

## [0.4.1](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.4.0...aether-llm-codegen-v0.4.1) - 2027-01-02

### Added

- add xAI API key and Grok Build subscription support ([#821](https://github.com/contextbridge/aether/pull/821))

## [0.4.0](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.3.9...aether-llm-codegen-v0.4.0) - 2027-01-01

### Other

- *(acp)* [**breaking**] simplify session handling and remove remote hosting ([#815](https://github.com/contextbridge/aether/pull/815))

## [0.3.9](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.3.8...aether-llm-codegen-v0.3.9) - 2026-12-21

### Added

- *(llm)* add Vertex AI provider for Gemini 4 ([#792](https://github.com/contextbridge/aether/pull/792))

## [0.3.8](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.3.7...aether-llm-codegen-v0.3.8) - 2026-12-20

### Other

- *(build)* reduce Rust debug info and integration test linking ([#787](https://github.com/contextbridge/aether/pull/787))

## [0.3.7](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.3.6...aether-llm-codegen-v0.3.7) - 2026-12-16

### Other

- update Cargo.toml dependencies

## [0.3.6](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.3.5...aether-llm-codegen-v0.3.6) - 2026-12-14

### Fixed

- *(llm)* route US Bedrock GPT-6.3 profiles through Responses ([#762](https://github.com/contextbridge/aether/pull/762))

## [0.3.5](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.3.4...aether-llm-codegen-v0.3.5) - 2026-12-14

### Added

- *(cli)* clarify credential checks and onboard OpenAI and Anthropic compatible endpoints ([#753](https://github.com/contextbridge/aether/pull/753))

## [0.3.4](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.3.3...aether-llm-codegen-v0.3.4) - 2026-12-11

### Added

- *(llm)* update models and add gpt-6.3-astra to codex provider ([#744](https://github.com/contextbridge/aether/pull/744))

## [0.3.3](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.3.2...aether-llm-codegen-v0.3.3) - 2026-12-05

### Other

- update Cargo.toml dependencies

## [0.3.2](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.3.1...aether-llm-codegen-v0.3.2) - 2026-12-01

### Fixed

- *(llm)* raise Codex GPT-6 context defaults to 500k ([#701](https://github.com/contextbridge/aether/pull/701))

## [0.3.1](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.3.0...aether-llm-codegen-v0.3.1) - 2026-11-23

### Fixed

- *(llm)* keep responses system prompts in the cacheable prefix ([#682](https://github.com/contextbridge/aether/pull/682))

## [0.3.0](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.35...aether-llm-codegen-v0.3.0) - 2026-11-17

### Added

- *(llm)* add gpt-6.2 sol and astra to codex provider ([#677](https://github.com/contextbridge/aether/pull/677))

### Other

- [**breaking**] rename Wisp to Foxfire and extract it to a separate repo, standardize ACP reporting ([#674](https://github.com/contextbridge/aether/pull/674))
- replace hand-rolled code with existing dependencies ([#652](https://github.com/contextbridge/aether/pull/652))

## [0.2.35](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.34...aether-llm-codegen-v0.2.35) - 2026-11-03

### Added

- add gpt-6.1-terra to codex subscription models ([#642](https://github.com/contextbridge/aether/pull/642))

## [0.2.34](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.33...aether-llm-codegen-v0.2.34) - 2026-10-20

### Fixed

- *(llm)* send adaptive thinking to Claude and replay reasoning in order ([#622](https://github.com/contextbridge/aether/pull/622))

## [0.2.33](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.32...aether-llm-codegen-v0.2.33) - 2026-10-19

### Other

- updated the following local packages: aether-utils

## [0.2.32](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.31...aether-llm-codegen-v0.2.32) - 2026-10-19

### Other

- Cut lines of code  ([#606](https://github.com/contextbridge/aether/pull/606))

## [0.2.31](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.30...aether-llm-codegen-v0.2.31) - 2026-10-08

### Other

- updated the following local packages: aether-utils

## [0.2.30](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.29...aether-llm-codegen-v0.2.30) - 2026-10-03

### Other

- updated the following local packages: aether-utils

## [0.2.29](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.28...aether-llm-codegen-v0.2.29) - 2026-10-01

### Added

- add gpt-6.1-sol to codex subscription models ([#548](https://github.com/contextbridge/aether/pull/548))

### Fixed

- support bedrock gpt-6.1-sol routing and clean up dependencies ([#553](https://github.com/contextbridge/aether/pull/553))

## [0.2.28](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.27...aether-llm-codegen-v0.2.28) - 2026-09-27

### Other

- updated the following local packages: aether-utils

## [0.2.27](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.26...aether-llm-codegen-v0.2.27) - 2026-09-24

### Fixed

- route Bedrock US GPT-6 profiles through Runtime Responses ([#517](https://github.com/contextbridge/aether/pull/517))

## [0.2.26](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.25...aether-llm-codegen-v0.2.26) - 2026-09-23

### Added

- *(llm)* add Xiaomi provider ([#505](https://github.com/contextbridge/aether/pull/505))
- add Codex GPT-6 subscription models ([#513](https://github.com/contextbridge/aether/pull/513))

## [0.2.25](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.24...aether-llm-codegen-v0.2.25) - 2026-09-20

### Other

- updated the following local packages: aether-utils

## [0.2.24](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.23...aether-llm-codegen-v0.2.24) - 2026-09-16

### Added

- support explicitly disabling model reasoning ([#477](https://github.com/contextbridge/aether/pull/477))

## [0.2.23](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.22...aether-llm-codegen-v0.2.23) - 2026-09-09

### Other

- *(llm)* Add astra to codex provider and update context window sizes

## [0.2.22](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.21...aether-llm-codegen-v0.2.22) - 2026-09-03

### Fixed

- *(llm)* propagate prompt cache affinity to supported providers ([#414](https://github.com/contextbridge/aether/pull/414))

## [0.2.21](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.20...aether-llm-codegen-v0.2.21) - 2026-08-27

### Other

- updated the following local packages: aether-utils

## [0.2.20](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.19...aether-llm-codegen-v0.2.20) - 2026-08-22

### Other

- updated the following local packages: aether-utils

## [0.2.19](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.18...aether-llm-codegen-v0.2.19) - 2026-08-19

### Other

- scheduled code-cleanup ([#331](https://github.com/contextbridge/aether/pull/331))

## [0.2.18](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.17...aether-llm-codegen-v0.2.18) - 2026-07-28

### Fixed

- *(aether-telemetry)* Include reasoning tokens and pricing information ([#301](https://github.com/contextbridge/aether/pull/301))

### Other

- *(deps)* bump prettyplease from 0.2.37 to 0.3.0 ([#286](https://github.com/contextbridge/aether/pull/286))

## [0.2.17](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.16...aether-llm-codegen-v0.2.17) - 2026-07-27

### Added

- *(llm)* Add support for bedrock mantle models ([#293](https://github.com/contextbridge/aether/pull/293))

## [0.2.16](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.15...aether-llm-codegen-v0.2.16) - 2026-07-20

### Added

- add Microsoft Foundry and Fireworks providers ([#234](https://github.com/contextbridge/aether/pull/234))

## [0.2.15](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.14...aether-llm-codegen-v0.2.15) - 2026-07-13

### Other

- updated the following local packages: aether-utils

## [0.2.14](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.13...aether-llm-codegen-v0.2.14) - 2026-07-13

### Added

- *(aether-cli)* Add support for exporting genai OTEL traces ([#219](https://github.com/contextbridge/aether/pull/219))

## [0.2.13](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.12...aether-llm-codegen-v0.2.13) - 2026-07-09

### Other

- Update models ([#214](https://github.com/contextbridge/aether/pull/214))

## [0.2.12](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.11...aether-llm-codegen-v0.2.12) - 2026-06-18

### Other

- Move a bunch of errors to using thiserror ([#160](https://github.com/contextbridge/aether/pull/160))

## [0.2.11](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.10...aether-llm-codegen-v0.2.11) - 2026-06-13

### Other

- updated the following local packages: aether-utils

## [0.2.10](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.9...aether-llm-codegen-v0.2.10) - 2026-06-10

### Other

- update Cargo.toml dependencies

## [0.2.9](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.8...aether-llm-codegen-v0.2.9) - 2026-05-31

### Fixed

- *(aether-cli)* Onboarding ([#112](https://github.com/contextbridge/aether/pull/112))

## [0.2.8](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.7...aether-llm-codegen-v0.2.8) - 2026-05-16

### Fixed

- *(llm)* Use prompt caching on Bedrock models that support prompt caching ([#75](https://github.com/contextbridge/aether/pull/75))

### Other

- *(llm-codegen)* Cleanup string munging and use quote crate ([#77](https://github.com/contextbridge/aether/pull/77))

## [0.2.7](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.6...aether-llm-codegen-v0.2.7) - 2026-05-13

### Added

- *(llm)* Support bedrock inferance profile arns in model strings

## [0.2.6](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.5...aether-llm-codegen-v0.2.6) - 2026-05-12

### Other

- updated the following local packages: aether-utils

## [0.2.5](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.4...aether-llm-codegen-v0.2.5) - 2026-05-08

### Other

- updated the following local packages: aether-utils

## [0.2.4](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.3...aether-llm-codegen-v0.2.4) - 2026-05-05

### Other

- port to contextbridge org

## [0.2.3](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.2...aether-llm-codegen-v0.2.3) - 2026-05-03

### Fixed

- *(llm)* Set codex context window limit for gpt to 272k subscription limit

## [0.2.2](https://github.com/contextbridge/aether/compare/aether-llm-codegen-v0.2.1...aether-llm-codegen-v0.2.2) - 2026-04-29

### Other

- updated the following local packages: aether-utils

## [aether-llm-codegen-v0.2.1] - 2026-04-27
