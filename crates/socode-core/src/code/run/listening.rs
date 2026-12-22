//! Which ports an agent's backgrounded shell commands listen on. Claude
//! runs such a command as a shell of its own CLI's process tree, which is
//! this app's; a port counts for a command when the process that listens
//! on it, or one of its ancestors below this app, runs that command line
//! and an agent CLI is among those ancestors.
use std::collections::HashMap;

/// A command this short matches too much to say anything.
const SHORTEST: usize = 3;
/// How far up a listener's ancestors are followed.
const DEPTH: usize = 64;

/// One process: its parent and its command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Process {
    pub ppid: u32,
    pub args: String,
}

/// For each of `commands`, the ports (ascending) that a process this app
/// started for it listens on. Blocking: it runs `ps` and `lsof`.
pub fn ports_of_commands(commands: &[String]) -> Vec<Vec<u16>> {
    #[cfg(unix)]
    {
        let listeners: HashMap<u16, u32> = crate::db::tunnel::listeners()
            .into_iter()
            .map(|(port, listener)| (port, listener.pid))
            .collect();
        if listeners.is_empty() {
            return vec![Vec::new(); commands.len()];
        }
        match_ports(commands, &listeners, &processes(), std::process::id())
    }
    #[cfg(not(unix))]
    {
        vec![Vec::new(); commands.len()]
    }
}

#[cfg(unix)]
fn processes() -> HashMap<u32, Process> {
    let Ok(output) = std::process::Command::new("ps")
        .args(["-axww", "-o", "pid=", "-o", "ppid=", "-o", "command="])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
    else {
        return HashMap::new();
    };
    parse_ps(&String::from_utf8_lossy(&output.stdout))
}

/// `ps -o pid= -o ppid= -o command=` lines.
pub(crate) fn parse_ps(text: &str) -> HashMap<u32, Process> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let pid = parts.next()?.parse().ok()?;
            let ppid = parts.next()?.parse().ok()?;
            let args = parts.collect::<Vec<_>>().join(" ");
            Some((pid, Process { ppid, args }))
        })
        .collect()
}

/// A command line without quotes, backslashes and repeated spaces: the
/// shell an agent's CLI starts wraps the command in quotes of its own.
fn plain(text: &str) -> String {
    let unquoted: String = text
        .chars()
        .filter(|c| !matches!(c, '\'' | '"' | '\\'))
        .collect();
    unquoted.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn looks_like_agent(args: &str) -> bool {
    let program = args.split_whitespace().next().unwrap_or_default();
    let lower = args.to_lowercase();
    program.to_lowercase().contains("claude") || lower.contains("@anthropic-ai/claude-code")
}

pub(crate) fn match_ports(
    commands: &[String],
    listeners: &HashMap<u16, u32>,
    processes: &HashMap<u32, Process>,
    ours: u32,
) -> Vec<Vec<u16>> {
    let wanted: Vec<String> = commands.iter().map(|command| plain(command)).collect();
    let mut found = vec![Vec::new(); commands.len()];
    for (&port, &pid) in listeners {
        // The listener and its ancestors up to this app, if it is one of ours.
        let mut chain = Vec::new();
        let mut at = pid;
        let mut ours_found = false;
        for _ in 0..DEPTH {
            if at == ours {
                ours_found = true;
                break;
            }
            let Some(process) = processes.get(&at) else {
                break;
            };
            chain.push(process);
            if process.ppid == at || process.ppid <= 1 {
                break;
            }
            at = process.ppid;
        }
        if !ours_found || !chain.iter().any(|process| looks_like_agent(&process.args)) {
            continue;
        }
        for (index, command) in wanted.iter().enumerate() {
            if command.len() < SHORTEST {
                continue;
            }
            if chain
                .iter()
                .any(|process| plain(&process.args).contains(command.as_str()))
            {
                found[index].push(port);
            }
        }
    }
    for ports in &mut found {
        ports.sort_unstable();
        ports.dedup();
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    const PS: &str = "\
  100     1 /Applications/SOCode.app/Contents/MacOS/socode
  200   100 /Users/me/.local/bin/claude --output-format stream-json
  300   200 /bin/zsh -c -l source /tmp/snapshot.sh && eval 'npx expo start --port 8081' < /dev/null
  310   300 node /repo/node_modules/.bin/expo start --port 8081
  400   200 /bin/zsh -c -l eval 'python3 -m http.server 9000'
  500   100 /bin/zsh -l
  510   500 npx expo start --port 8081
  600     1 node elsewhere.js
";

    fn listeners(pairs: &[(u16, u32)]) -> HashMap<u16, u32> {
        pairs.iter().copied().collect()
    }

    #[test]
    fn a_port_belongs_to_the_agent_command_that_started_it() {
        let commands = vec![
            "npx expo start --port 8081".to_owned(),
            "python3 -m http.server 9000".to_owned(),
        ];
        let found = match_ports(
            &commands,
            &listeners(&[(8081, 310), (19000, 310), (9000, 400)]),
            &parse_ps(PS),
            100,
        );
        assert_eq!(found, vec![vec![8081, 19000], vec![9000]]);
    }

    #[test]
    fn the_users_own_terminal_and_other_apps_do_not_count() {
        let commands = vec!["npx expo start --port 8081".to_owned()];
        // 510 runs the same command in the user's terminal, 600 is not ours.
        let found = match_ports(
            &commands,
            &listeners(&[(8081, 510), (3000, 600)]),
            &parse_ps(PS),
            100,
        );
        assert_eq!(found, vec![Vec::<u16>::new()]);
    }

    #[test]
    fn quotes_in_the_command_do_not_hide_it() {
        let ps = "\
  100     1 socode
  200   100 claude
  300   200 /bin/zsh -c eval 'node -e \"require(\\'http\\').createServer().listen(4000)\"'
";
        let commands = vec![r#"node -e "require('http').createServer().listen(4000)""#.to_owned()];
        let found = match_ports(&commands, &listeners(&[(4000, 300)]), &parse_ps(ps), 100);
        assert_eq!(found, vec![vec![4000]]);
    }

    #[test]
    fn a_tiny_command_matches_nothing() {
        let found = match_ports(
            &["ls".to_owned()],
            &listeners(&[(8081, 310)]),
            &parse_ps(PS),
            100,
        );
        assert_eq!(found, vec![Vec::<u16>::new()]);
    }
}
