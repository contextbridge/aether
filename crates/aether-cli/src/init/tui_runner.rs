use super::{HarnessIntegration, InitError, Preset, SettingsInitArgs, supported_providers};
use clap::ValueEnum;
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use llm::catalog::{Provider, parse_gateway_model};
use llm::{ProviderAuthMode, provider_connection::compatible_url};
use ratatui::{
    style::{Color, Stylize},
    text::Line,
    widgets::{Paragraph, Wrap},
};
use std::io;

pub struct Wizard<T>(pub T);

type Screen = Vec<Line<'static>>;

pub(super) fn run(args: &mut SettingsInitArgs) -> Result<(Provider, Preset), InitError> {
    let result = ratatui::try_init().map_err(InitError::Terminal).and_then(|mut terminal| {
        Wizard(|lines: Screen| {
            terminal
                .draw(|frame| frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), frame.area()))?;
            Ok(match event::read()? {
                Event::Key(key) if key.kind != KeyEventKind::Release => key.code,
                _ => KeyCode::Null,
            })
        })
        .configure(args, |key| std::env::var_os(key).is_some())
    });
    ratatui::restore();
    result
}

impl<T: FnMut(Screen) -> io::Result<KeyCode>> Wizard<T> {
    pub fn configure(
        &mut self,
        args: &mut SettingsInitArgs,
        is_set: impl Fn(&str) -> bool,
    ) -> Result<(Provider, Preset), InitError> {
        let provider = match args.provider {
            Some(provider) => provider,
            None => self.provider(args, is_set)?,
        };
        let preset = match args.preset {
            Some(preset) => preset,
            None => self.choose(
                "Choose a preset:",
                &[
                    ("Minimal — one agent with bash + skills only", Preset::Minimal),
                    (
                        "Batteries-included — Plan + Build + Explore agents wired to coding/skills/subagents",
                        Preset::BatteriesIncluded,
                    ),
                ],
            )?,
        };
        if preset == Preset::BatteriesIncluded && args.harnesses.is_empty() {
            let option = |h: &HarnessIntegration| (format!("{} - {}", h.title(), h.description()), *h);
            let options = HarnessIntegration::value_variants().iter().map(option).collect::<Vec<_>>();
            let mut checked = vec![true; options.len()];
            let title = "Load prompts, skills, and rules from other harness conventions?";
            self.menu(title, &options, Some(&mut checked), &[])?;
            args.harnesses = options.into_iter().zip(checked).filter_map(|((_, h), yes)| yes.then_some(h)).collect();
        }
        Ok((provider, preset))
    }

    fn provider(&mut self, args: &mut SettingsInitArgs, is_set: impl Fn(&str) -> bool) -> Result<Provider, InitError> {
        let mut options = Vec::new();
        for provider in supported_providers() {
            let Some(key) = provider.required_env_var() else { continue };
            let status = if is_set(key) { format!("✓ ${key} set") } else { format!("⚠ ${key} not set") };
            options.push((format!("{:<14} {status}", provider.display_name()), Some(provider)));
        }
        let sections = [
            (0, "API key providers\nAether found the following keys in your env, it did not read their values."),
            (options.len(), "Other providers\nIf you don't want to use an API key."),
        ];
        options.extend([
            ("Codex          Sign in with ChatGPT".into(), Some(Provider::Codex)),
            ("Grok Build     Sign in with Grok".into(), Some(Provider::GrokBuild)),
            ("AWS Bedrock    Uses default provider chain".into(), Some(Provider::Bedrock)),
            ("Custom         OpenAI or Anthropic-compatible endpoint".into(), None),
        ]);
        let index = self.menu("Choose a provider:", &options, None, &sections)?;
        options[index].1.map_or_else(|| self.custom(args), Ok)
    }

    fn custom(&mut self, args: &mut SettingsInitArgs) -> Result<Provider, InitError> {
        let (provider, suffix) = self.choose(
            "Choose an API protocol:",
            &[
                ("OpenAI-compatible — Chat Completions", (Provider::OpenaiCompatible, "chat/completions")),
                ("Anthropic-compatible — Messages", (Provider::AnthropicCompatible, "v1/messages")),
            ],
        )?;
        let url = self.input("API base URL:", &format!("Aether appends /{suffix} to this URL."), |url| {
            compatible_url(url).map(|_| url.trim_end_matches('/').to_owned())
        })?;
        let destination = format!("Requests will be sent to {url}/{suffix}");
        args.url = Some(url);
        args.model = Some(self.input("Model ID:", &destination, parse_gateway_model)?);
        args.auth = Some(self.choose(
            "Choose authentication:",
            &[
                ("API key (add apiKey to user settings after setup)", ProviderAuthMode::Default),
                ("None (local or unauthenticated endpoint)", ProviderAuthMode::None),
            ],
        )?);
        args.context_window = self.input(
            "Context window in tokens (optional):",
            "Leave blank if unknown. Automatic context-based compaction needs this limit.",
            |s| (!s.is_empty()).then(|| s.parse()).transpose().map_err(|_| "Enter a positive whole number.".into()),
        )?;
        Ok(provider)
    }

    fn choose<U: Copy>(&mut self, title: &str, choices: &[(&str, U)]) -> Result<U, InitError> {
        let index = self.menu(title, choices, None, &[])?;
        Ok(choices[index].1)
    }

    fn menu<U>(
        &mut self,
        title: &str,
        options: &[(impl AsRef<str>, U)],
        mut checked: Option<&mut [bool]>,
        sections: &[(usize, &str)],
    ) -> Result<usize, InitError> {
        let (markers, help) = match checked {
            Some(_) => (["[ ]", "[x]"], "↑/↓ to move · Space to toggle"),
            None => (["○", "●"], "↑/↓ to move"),
        };
        let mut cursor = 0;
        loop {
            let mut lines = Vec::new();
            for (i, (label, _)) in options.iter().enumerate() {
                if let Some((heading, note)) = sections.iter().find(|s| s.0 == i).and_then(|s| s.1.split_once('\n')) {
                    lines.extend((i != 0).then(Line::default));
                    lines.push(heading.to_owned().bold().into());
                    lines.extend(note.lines().map(|line| Line::from(line.to_owned()).dark_gray()));
                    lines.push(Line::default());
                }
                let selected = checked.as_ref().map_or(i == cursor, |flags| flags[i]);
                let line = Line::from(format!("{} {}", markers[usize::from(selected)], label.as_ref()));
                let line = if selected || i == cursor { line.fg(GOLD) } else { line };
                lines.push(if checked.is_some() && i == cursor { line.bold() } else { line });
            }
            match (self.step(title, lines, help)?, &mut checked) {
                (KeyCode::Enter, _) => return Ok(cursor),
                (KeyCode::Up, _) => cursor = (cursor + options.len() - 1) % options.len(),
                (KeyCode::Down, _) => cursor = (cursor + 1) % options.len(),
                (KeyCode::Char(' '), Some(flags)) => flags[cursor].toggle(),
                _ => {}
            }
        }
    }

    fn input<U>(&mut self, title: &str, hint: &str, parse: impl Fn(&str) -> Result<U, String>) -> Result<U, InitError> {
        let (mut value, mut error) = (String::new(), String::new());
        loop {
            let lines = vec![hint.to_owned().into(), format!("> {value}▏").into(), error.clone().red().into()];
            let key = self.step(title, lines, "Type a value")?;
            error.clear();
            match key {
                KeyCode::Char(c) => value.push(c),
                KeyCode::Backspace => _ = value.pop(),
                KeyCode::Enter => match parse(value.trim()) {
                    Ok(parsed) => return Ok(parsed),
                    Err(message) => error = message,
                },
                _ => {}
            }
        }
    }

    fn step(&mut self, title: &str, body: Screen, help: &str) -> Result<KeyCode, InitError> {
        let mut lines = vec![title.to_owned().fg(GOLD).into(), Line::default()];
        lines.extend(body);
        lines.extend([Line::default(), format!("  {help} · Enter to confirm · Esc to cancel").dark_gray().into()]);
        match (self.0)(lines)? {
            KeyCode::Esc => Err(InitError::Cancelled),
            key => Ok(key),
        }
    }
}

const GOLD: Color = Color::Rgb(255, 215, 0);
