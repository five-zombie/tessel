# Privacy Policy — Tessel

**Effective Date**: December 23, 2026  
**Publisher**: The Five Zombie Org  
**Homepage**: https://fivezombies.org  
**Repository**: https://github.com/five-zombie/tessel

---

## 1. Local-First Architecture & Zero Telemetry

Tessel is a local-first desktop application and local Model Context Protocol (MCP) server built in Pure Rust.

- **No analytics or telemetry**: Tessel does **not** collect, track, transmit, or sell usage analytics, crash dumps, behavioral telemetry, or personal data to The Five Zombie Org or any third party.
- **Local storage only**: All project files (`.tessel`, `.tesselstudio`), exported assets (`.glb`, `.obj`, `.stl`, `.vox`, `.png`, `.gif`), and rotating diagnostic logs remain strictly on your local device.

## 2. MCP Server Data Handling

When running Tessel's MCP server (`stdio` or local GUI HTTP server):

- **Loopback-only HTTP binding**: The live GUI HTTP MCP server binds exclusively to `127.0.0.1` (localhost) and enforces mandatory bearer-token authentication (`Authorization: Bearer <token>`), `Origin` header validation, and bounded concurrency limits.
- **Sandboxed filesystem access**: File read/write operations are strictly confined to your configured export directory or explicitly authorized workspace directories; path traversal outside sandbox boundaries is rejected.
- **No external network access**: Tessel MCP tools operate strictly on your local scene and local sandboxed workspace (`openWorldHint: false`) and never transmit scene data, credentials, or files over the internet.

## 3. Optional Direct AI Integration

Tessel includes an optional, user-initiated **Direct AI** panel that lets you connect your own third-party LLM provider (such as OpenAI-compatible, Anthropic, or Gemini endpoints):

- **Opt-in only**: No outbound network requests are made unless you explicitly configure an API provider and submit a prompt in the Direct AI panel.
- **Credential storage**: API keys you enter are stored locally using your operating system's native secret keyring (macOS Keychain, Windows Credential Manager, or Linux Secret Service) and are sent only to the provider endpoint you explicitly configured.
- **Third-party provider terms**: Data sent to a third-party AI provider you configure is governed by that provider's privacy policy.

## 4. Data Retention & Deletion

Because Tessel stores all projects, exports, logs, and optional API keys strictly on your local machine, you have full control to inspect, back up, or delete all data at any time by removing your local project directories, log files, or OS keyring entries.

## 5. Contact

If you have questions, security reports, or privacy inquiries regarding Tessel, please contact:

- **Primary Support**: support@fivezombies.org
- **Alternative Contact**: fivezombieorg@gmail.com
- **Website**: https://fivezombies.org
- **Issue Tracker**: https://github.com/five-zombie/tessel/issues
