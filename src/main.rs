use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use hyperscreen::config::{config_path, Config, SlotPatch};
use hyperscreen::ipc::{call, Request, Response, Status};
use hyperscreen::schedule::{Slot, TimeOfDay};

#[derive(Parser)]
#[command(
    name = "hyperscreen",
    version,
    about = "Brightness and blue-light control for Hyprland, with schedules"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the daemon (start it from Hyprland: exec-once = hyperscreen daemon)
    Daemon,
    /// Show the current state
    Status {
        /// Machine-readable JSON
        #[arg(long)]
        json: bool,
        /// JSON for a Waybar custom module (text, tooltip, class)
        #[arg(long, conflicts_with = "json")]
        waybar: bool,
    },
    /// Set a fixed look until `auto`
    Set {
        /// Colour temperature in Kelvin (1000-10000, 6500 = neutral)
        #[arg(short, long)]
        temperature: Option<u32>,
        /// Brightness in percent (10-100)
        #[arg(short, long)]
        brightness: Option<u8>,
    },
    /// Set or nudge brightness: `80`, `+5`, `-5`
    Brightness {
        #[arg(allow_hyphen_values = true)]
        value: String,
    },
    /// Set or nudge temperature: `4500`, `+250`, `-250`
    Temp {
        #[arg(allow_hyphen_values = true)]
        value: String,
    },
    /// Follow the schedule again
    #[command(alias = "on")]
    Auto,
    /// Disable the filter (neutral screen)
    Off,
    /// Switch between off and auto
    Toggle,
    /// Re-read the config file
    Reload,
    /// Manage schedule slots
    Schedule {
        #[command(subcommand)]
        action: ScheduleCmd,
    },
    /// Print the config file path
    ConfigPath,
}

#[derive(Subcommand)]
enum ScheduleCmd {
    /// List slots
    List,
    /// Add a slot (the filter is on from FROM to TO, wrapping past midnight if TO < FROM)
    Add {
        #[arg(long)]
        from: String,
        #[arg(long)]
        to: String,
        #[arg(short, long, default_value_t = 4500)]
        temperature: u32,
        #[arg(short, long, default_value_t = 90)]
        brightness: u8,
    },
    /// Change an existing slot; only the options you give are changed
    Edit {
        /// Slot number from `list`
        index: usize,
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        to: Option<String>,
        #[arg(short, long)]
        temperature: Option<u32>,
        #[arg(short, long)]
        brightness: Option<u8>,
    },
    /// Remove a slot by its number from `list`
    Remove { index: usize },
    /// Remove all slots
    Clear,
}

enum Value {
    Absolute(i32),
    Relative(i32),
}

fn parse_value(s: &str) -> Result<Value> {
    let n: i32 = s
        .trim()
        .parse()
        .with_context(|| format!("invalid number '{s}'"))?;
    Ok(if s.trim().starts_with(['+', '-']) {
        Value::Relative(n)
    } else {
        Value::Absolute(n)
    })
}

fn expect_ok(r: Response) -> Result<Status> {
    match (r.ok, r.status) {
        (true, Some(s)) => Ok(s),
        _ => bail!(
            "{}",
            r.error.unwrap_or_else(|| "unknown daemon error".into())
        ),
    }
}

fn describe(s: &Status) -> String {
    let mut out = format!("{}: {}K, {}%", s.mode, s.temperature, s.brightness);
    if let Some(slot) = &s.slot {
        out += &format!(" (slot {slot})");
    }
    if s.blocked {
        out += " [BLOCKED by another client]";
    }
    out
}

fn waybar(s: Option<&Status>) -> serde_json::Value {
    match s {
        None => {
            serde_json::json!({"text": "\u{f0599}?", "tooltip": "hyperscreen daemon not running", "class": "offline"})
        }
        Some(s) => {
            let (icon, class) = match (s.mode.as_str(), s.active) {
                ("off", _) => ("\u{f0599}", "off"),
                ("manual", _) => ("\u{f00df}", "manual"),
                (_, true) => ("\u{f0594}", "night"),
                (_, false) => ("\u{f0599}", "idle"),
            };
            let text = if s.active {
                format!("{icon} {}K {}%", s.temperature, s.brightness)
            } else {
                icon.to_string()
            };
            serde_json::json!({"text": text, "tooltip": describe(s), "class": class, "percentage": s.brightness})
        }
    }
}

fn reload_daemon() {
    match call(&Request::Reload) {
        Ok(r) if r.ok => println!("daemon reloaded"),
        Ok(r) => eprintln!(
            "daemon rejected the config: {}",
            r.error.unwrap_or_default()
        ),
        Err(_) => println!("(daemon not running: the change applies on next start)"),
    }
}

fn schedule(action: ScheduleCmd) -> Result<()> {
    let path = config_path();
    let mut cfg = Config::load(&path)?;
    match action {
        ScheduleCmd::List => {
            if cfg.slots.is_empty() {
                println!("no slots: the screen stays neutral in auto mode");
            }
            for (i, s) in cfg.slots.iter().enumerate() {
                println!(
                    "{}. {}  {}K  {}%",
                    i + 1,
                    s.label(),
                    s.temperature,
                    s.brightness
                );
            }
            return Ok(());
        }
        ScheduleCmd::Add {
            from,
            to,
            temperature,
            brightness,
        } => {
            let slot = Slot {
                start: TimeOfDay::parse(&from)?,
                end: TimeOfDay::parse(&to)?,
                temperature,
                brightness,
            };
            slot.validate()?;
            println!(
                "added {}  {}K  {}%",
                slot.label(),
                slot.temperature,
                slot.brightness
            );
            cfg.slots.push(slot);
        }
        ScheduleCmd::Edit {
            index,
            from,
            to,
            temperature,
            brightness,
        } => {
            if from.is_none() && to.is_none() && temperature.is_none() && brightness.is_none() {
                bail!("nothing to change: give --from, --to, --temperature or --brightness");
            }
            if index == 0 {
                bail!("slot numbers start at 1");
            }
            let patch = SlotPatch {
                start: from.as_deref().map(TimeOfDay::parse).transpose()?,
                end: to.as_deref().map(TimeOfDay::parse).transpose()?,
                temperature,
                brightness,
            };
            cfg.edit_slot(index - 1, patch)?;
            let s = &cfg.slots[index - 1];
            println!(
                "slot {index} is now {}  {}K  {}%",
                s.label(),
                s.temperature,
                s.brightness
            );
        }
        ScheduleCmd::Remove { index } => {
            if index == 0 || index > cfg.slots.len() {
                bail!("no slot {index} (there are {})", cfg.slots.len());
            }
            let s = cfg.slots.remove(index - 1);
            println!("removed {}", s.label());
        }
        ScheduleCmd::Clear => {
            cfg.slots.clear();
            println!("all slots removed");
        }
    }
    cfg.save(&path)?;
    reload_daemon();
    Ok(())
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let req = match cli.cmd {
        Cmd::Daemon => return hyperscreen::daemon::run(),
        Cmd::ConfigPath => {
            println!("{}", config_path().display());
            return Ok(());
        }
        Cmd::Schedule { action } => return schedule(action),
        Cmd::Status { json, waybar: wb } => {
            let resp = call(&Request::Status);
            if wb {
                let status = resp.ok().and_then(|r| r.status);
                println!("{}", waybar(status.as_ref()));
                return Ok(());
            }
            let s = expect_ok(resp?)?;
            println!(
                "{}",
                if json {
                    serde_json::to_string(&s)?
                } else {
                    describe(&s)
                }
            );
            return Ok(());
        }
        Cmd::Set {
            temperature,
            brightness,
        } => {
            if temperature.is_none() && brightness.is_none() {
                bail!("give at least --temperature or --brightness");
            }
            Request::Set {
                temperature,
                brightness,
            }
        }
        Cmd::Brightness { value } => match parse_value(&value)? {
            Value::Absolute(n) => Request::Set {
                temperature: None,
                brightness: Some(n.clamp(0, 255) as u8),
            },
            Value::Relative(n) => Request::Adjust {
                temperature: 0,
                brightness: n,
            },
        },
        Cmd::Temp { value } => match parse_value(&value)? {
            Value::Absolute(n) => Request::Set {
                temperature: Some(n.max(0) as u32),
                brightness: None,
            },
            Value::Relative(n) => Request::Adjust {
                temperature: n,
                brightness: 0,
            },
        },
        Cmd::Auto => Request::Auto,
        Cmd::Off => Request::Off,
        Cmd::Toggle => Request::Toggle,
        Cmd::Reload => Request::Reload,
    };
    println!("{}", describe(&expect_ok(call(&req)?)?));
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("hyperscreen: {e:#}");
        std::process::exit(1);
    }
}
