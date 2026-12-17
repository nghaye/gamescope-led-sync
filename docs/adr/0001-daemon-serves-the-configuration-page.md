# The daemon serves the configuration page

The configuration page and its HTTP API live inside the Rust daemon, not in the
Decky plugin's Python backend nor in a separate process. The page has to show
the exact colors sent to the strip and apply edits instantly, and only the
daemon knows them. It also makes the daemon the single writer of the config
file: the plugin becomes one more API client, which removes the second
validator, the journal parsing and the pause signal the prototype relied on.

## Considered Options

- **Plugin backend (Python)**: no HTTP code in the daemon, but the page would
  depend on Decky and need its own channel to the live colors.
- **Separate process**: isolates failures, at the price of a second service to
  install and an IPC protocol to maintain.

## Consequences

The page is unreachable while the daemon is stopped, and the daemon now listens
on the local network, hence the optional password.
