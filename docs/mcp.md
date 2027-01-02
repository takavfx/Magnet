# Magnet MCP

Magnet serves Streamable HTTP at `http://127.0.0.1:48761/mcp` by default while the active library has MCP enabled. Settings are saved per library. Enable **Settings → MCP → Enable MCP**, then separately enable image sharing, tag editing and tab creation as needed. Change **Server port** and press **Apply port** to restart the server on that port. **Copy URL** copies the current endpoint; **Copy connection config** also includes the bearer token. All permissions default to off. Image sharing sends resized image content to the connected client; that client may send it to its AI provider.

The server binds to loopback, requires a session bearer token and rejects browser Origins. The token changes when the server restarts (including permission changes). **Copy connection config** copies the URL and authorization header for local HTTP clients. Treat this as a secret. A token file in Magnet's data directory is used by the stdio bridge; on Unix it is created with mode 0600 and removed on shutdown. A stale file after a crash is replaced at startup.

## Local clients and Claude Desktop

Build the bridge:

```sh
cargo build --release -p magnet-mcp --bin magnet-mcp-bridge
```

Start Magnet and enable MCP. Configure the client with the absolute path to the built executable:

```json
{
  "mcpServers": {
    "magnet": {
      "command": "/absolute/path/to/target/release/magnet-mcp-bridge"
    }
  }
}
```

On Windows use the `.exe` path. The bridge finds the default data directory and reads the current port from the `mcp-port` file beside the token. For a custom data directory set `MAGNET_MCP_TOKEN_FILE` to the absolute token file path. `MAGNET_MCP_TOKEN` and `MAGNET_MCP_PORT` can override the file values. A client can instead connect directly over HTTP with the copied bearer header. Never expose the local endpoint to the network.

## ChatGPT and remote Claude connectors

Cloud connectors cannot reach a desktop loopback address. For ChatGPT, OpenAI's Secure MCP Tunnel can launch the same stdio bridge on the machine running Magnet. An administrator must create and associate a tunnel with the appropriate workspace and provide its runtime credential. Configure `tunnel-client` with `--mcp-command /absolute/path/to/magnet-mcp-bridge`, run its profile, then select that tunnel when adding the custom MCP server. Follow the [Secure MCP Tunnel guide](https://developers.openai.com/api/docs/guides/secure-mcp-tunnels) for credentials and workspace setup. Tunnel access gives the workspace access to the enabled Magnet tools; restrict workspace access appropriately.

Claude Desktop local extensions or its local MCP configuration can use the bridge. Claude's remote connectors require a reachable remote endpoint and appropriate authentication; they cannot use the loopback URL directly. No public endpoint or OAuth server is included.

## Tools and behavior

- `get_library_status`, `search_files`, `list_tags`, `get_file_tags`: inspect the active library.
- `get_image_preview`: return resized image content when enabled. Unsupported formats can use an existing cached thumbnail.
- `preview_tag_plan` and `apply_tag_plan`: validate per-file additions, then show a confirmation dialog in Magnet. Plans expire after five minutes and are single use. Individual file failures are reported.
- `remove_tags`: remove a tag after a Magnet confirmation dialog.
- `list_browser_tabs`, `create_filtered_tab`: inspect or display tabs. Included tags use AND; excluded tags exclude their branches.

The server rejects operations against a library that has changed. Closing Magnet or disabling MCP stops the server. Reconnect after changing permissions or switching libraries if the client reports an expired connection.

## Skills

The instruction bundles in `skills/magnet-auto-tag`, `skills/magnet-filtered-tabs` and `skills/magnet-library` contain `SKILL.md` files. Install the relevant directories using your agent's skill mechanism. For clients without skill support, provide the instructions as a prompt. MCP connection setup is separate from skill installation.
