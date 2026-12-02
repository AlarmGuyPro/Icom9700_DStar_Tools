//! `ic9700-diag`: the first-stage diagnostic for the IC-9700 reflector app.
//!
//! It proves the riskiest pieces before any UI is built:
//!
//! 1. `radio`: log in to the radio's network control port and talk CI-V.
//! 2. `terminal`: act as the Terminal Mode gateway and record the radio's
//!    voice stream with health numbers.
//! 3. `reflector`: link to one XRF/XLX reflector, listen only.
//! 4. `all`: all three at once, forwarding reflector audio to the radio.
//!    This is the "do they coexist on one LAN port" test.
//! 5. `analyze`: replay a capture file from an earlier run.
//!
//! Every run writes a folder with `diag.log`, `capture.jsonl` and
//! `summary.json`. Zip that folder and send it back for analysis.

mod logs;
mod report;
mod run;

use std::net::Ipv4Addr;
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "ic9700-diag",
    version,
    about = "IC-9700 D-STAR Terminal Mode diagnostic (LAN only)"
)]
struct Cli {
    /// Folder that holds one sub-folder per run. Old runs beyond the newest 20 are pruned.
    #[arg(long, global = true, default_value = "ic9700-diag-logs")]
    log_dir: PathBuf,

    /// Also log every packet summary to the console (they are always in diag.log).
    #[arg(short, long, global = true)]
    verbose: bool,

    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Log in to the radio over the network and read its state over CI-V.
    Radio {
        #[command(flatten)]
        radio: RadioArgs,
        /// How long to stay connected, in seconds.
        #[arg(long, default_value_t = 30)]
        seconds: u64,
    },
    /// Act as the radio's Terminal Mode gateway and record what it sends.
    Terminal {
        #[command(flatten)]
        term: TerminalArgs,
        /// How long to listen, in seconds (0 = until Ctrl+C).
        #[arg(long, default_value_t = 0)]
        seconds: u64,
    },
    /// Link to one reflector over DExtra and log what you hear (listen only).
    Reflector {
        #[command(flatten)]
        refl: ReflectorArgs,
        /// How long to stay linked, in seconds (0 = until Ctrl+C).
        #[arg(long, default_value_t = 0)]
        seconds: u64,
    },
    /// Radio link, Terminal Mode gateway and reflector together.
    All {
        #[command(flatten)]
        radio: RadioArgs,
        #[command(flatten)]
        term: TerminalArgs,
        #[command(flatten)]
        refl: ReflectorArgs,
        /// Don't send reflector traffic to the radio.
        #[arg(long)]
        no_forward: bool,
        /// How long to run, in seconds (0 = until Ctrl+C).
        #[arg(long, default_value_t = 0)]
        seconds: u64,
    },
    /// Try a link request to several reflectors and report which answer.
    /// Tells a dead reflector apart from a blocked network path.
    Scan {
        /// Reflectors to try. Defaults to a mix of busy REF, XRF and XLX reflectors.
        /// REF reflectors are tried over DPlus, which registers your callsign first.
        #[arg(
            long,
            value_delimiter = ',',
            default_value = "REF030,REF001,REF014,XRF757,XRF002,XRF030,XRF021,XRF033,XRF038,XRF073"
        )]
        reflectors: Vec<String>,
        /// Module to ask for.
        #[arg(long, default_value = "C")]
        module: char,
        /// Your callsign for the link requests.
        #[arg(long = "link-callsign", default_value = "KQ4WLR")]
        link_callsign: String,
    },
    /// Replay a capture.jsonl from an earlier run and print stream health.
    Analyze { capture: PathBuf },
}

#[derive(Args, Clone)]
pub struct RadioArgs {
    /// The radio's IP address (MENU > SET > Network > IP Address).
    #[arg(long, default_value = "192.168.50.57")]
    pub radio_ip: Ipv4Addr,
    /// Control port (MENU > SET > Network > Control Port (UDP)).
    #[arg(long, default_value_t = 50001)]
    pub control_port: u16,
    /// Network user name (MENU > SET > Network > Network User1).
    #[arg(long, env = "ICOM_USER", default_value = "KQ4WLR")]
    pub user: String,
    /// Network password. Safer to set the ICOM_PASSWORD environment variable.
    #[arg(long, env = "ICOM_PASSWORD", hide_env_values = true)]
    pub password: String,
    /// Don't ask the radio for its audio stream.
    #[arg(long)]
    pub no_audio: bool,
    /// Switch the radio to DV mode once connected.
    #[arg(long)]
    pub set_dv: bool,
    /// Extra CI-V command(s) to send, as hex without the FE FE/address/FD
    /// wrapper. Example: --civ 1a050001 sends 1A 05 00 01. Can repeat.
    #[arg(long)]
    pub civ: Vec<String>,
}

#[derive(Args, Clone)]
pub struct TerminalArgs {
    /// Your callsign, used in the gateway fields of the replies.
    #[arg(long, default_value = "KQ4WLR")]
    pub callsign: String,
    /// Only answer this radio. Defaults to --radio-ip when that is given.
    #[arg(long)]
    pub only_radio: Option<Ipv4Addr>,
    /// Local address to listen on.
    #[arg(long, default_value = "0.0.0.0")]
    pub bind: Ipv4Addr,
    /// This PC's LAN address as the radio should use it. Worked out from
    /// the route to the radio when not given.
    #[arg(long)]
    pub advertise_ip: Option<Ipv4Addr>,
    /// Extra UDP ports to listen on, logging anything that arrives. Helps
    /// find out whether the radio sends to ports other than the usual three.
    #[arg(
        long,
        value_delimiter = ',',
        default_value = "12347,40001,40002,30051"
    )]
    pub sniff_ports: Vec<u16>,
}

#[derive(Args, Clone)]
pub struct ReflectorArgs {
    /// Reflector to link, such as REF030, XRF757 or XRF002. REF reflectors
    /// use DPlus (the callsign must be registered); the others use DExtra.
    #[arg(long, default_value = "REF030")]
    pub reflector: String,
    /// Reflector module letter.
    #[arg(long, default_value = "C")]
    pub module: char,
    /// Reflector host name or IP (several may be given, separated by commas).
    /// When not given, every address in the Pi-Star, XLX and bundled lists is tried.
    #[arg(long)]
    pub host: Option<String>,
    /// Module letter you appear as on the reflector.
    #[arg(long, default_value = "B")]
    pub local_module: char,
    /// Your callsign for the link.
    #[arg(long = "link-callsign", default_value = "KQ4WLR")]
    pub link_callsign: String,
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let session = logs::Session::start(&cli.log_dir, cli.verbose)?;
    let rt = tokio::runtime::Runtime::new()?;
    let result = rt.block_on(async {
        match cli.cmd {
            Cmd::Radio { radio, seconds } => run::radio_only(&session, radio, seconds).await,
            Cmd::Terminal { term, seconds } => {
                run::terminal_only(&session, term, None, seconds).await
            }
            Cmd::Reflector { refl, seconds } => run::reflector_only(&session, refl, seconds).await,
            Cmd::All {
                radio,
                term,
                refl,
                no_forward,
                seconds,
            } => run::all(&session, radio, term, refl, !no_forward, seconds).await,
            Cmd::Scan {
                reflectors,
                module,
                link_callsign,
            } => run::scan(&session, reflectors, module, link_callsign).await,
            Cmd::Analyze { capture } => run::analyze(&session, &capture),
        }
    });
    session.finish(&result);
    result
}
