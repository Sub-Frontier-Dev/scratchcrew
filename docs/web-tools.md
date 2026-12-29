# Web tools

`scratchcrew serve` gives agents web search, page reading and real browsers. Agents connect to it through MCP, the common standard that gives an agent extra tools, at `http://127.0.0.1:8890/mcp`.

| Tool | Behavior |
|---|---|
| `web_search` | Asks your own [SearXNG](https://github.com/searxng/searxng), a self-hosted search page, with a shared cache and a request queue |
| `web_fetch` | Reads a page as Markdown. If the site blocks plain requests or needs scripts, a real browser reads it. With `find`, it shows only the places with a word. A file, such as source code, comes with line numbers, and `offset` and `limit` give a part of it. |
| `browser_*` | Navigate, go back, snapshot, click, type, press a key, wait, tabs and close, through [Playwright MCP](https://github.com/microsoft/playwright-mcp) |

Workers use these tools for research. The same server also gives the [code index](code-index.md) tools.

## Start

1. Install Podman or Docker, with its `compose` command. For Podman, this is the package `podman-compose`. Our [container](container.md) has both. If your computer has Podman and Docker, scratchcrew uses Podman. It uses Docker if Podman has no `compose` command.
2. Run `scratchcrew up`. It picks the graphics card, writes `deploy/.env` and starts the containers: SearXNG and two browsers.
3. Run `scratchcrew serve`, and keep it running.
4. Run `scratchcrew doctor`. It tests the setup and says how to fix a problem. `scratchcrew status` shows which parts answer.

`scratchcrew down` stops the containers. The settings are in [configuration](configuration.md#top-level).

To connect Claude Code, run this command:

```bash
claude mcp add --scope user --transport http scratchcrew http://127.0.0.1:8890/mcp \
  --header "Authorization: Bearer $(scratchcrew token)" --header "X-Scratchcrew-Agent: claude-code"
```

If Claude Code runs as the orchestrator, allow it only the code tools of `scratchcrew`, and not the web tools. The orchestrator hands research to workers, and a web search on its model costs much more. Start a headless run with these options:

```bash
claude -p --allowedTools "Bash,Read,Write,Glob,Grep,Skill,TaskStop,Monitor,mcp__scratchcrew__code_index,mcp__scratchcrew__code_libraries,mcp__scratchcrew__search_graph,mcp__scratchcrew__get_code_snippet,mcp__scratchcrew__trace_path,mcp__scratchcrew__search_code,mcp__scratchcrew__code_lookup,mcp__scratchcrew__docs_search" \
  --disallowedTools "WebSearch,WebFetch,mcp__scratchcrew__web_search,mcp__scratchcrew__web_fetch" ...
```

### Use your own search server

You can also start a SearXNG server yourself. Then you need neither Podman nor Docker for scratchcrew:

1. Start the server. Enable its JSON format, as `deploy/searxng/settings.yml` does.
2. In `scratchcrew.toml`, set `searxng_url` to the address of the server, and set `browsers = []`.
3. Run `scratchcrew serve`. Leave out `scratchcrew up`.

## Browsers

Each browser is one container with its own profile. It shows a real window on a screen that exists only in memory, and it uses your graphics card. Scripts hide the usual signs of an automated browser. No setup passes every bot check.

- The browsers need an AMD or Intel graphics card. scratchcrew does not support NVIDIA cards. With `gpu = "auto"`, scratchcrew takes an AMD card first, then an Intel card.
- If scratchcrew runs [in a container](container.md#real-browsers), give that container the card with an option of `podman run` or `docker run`.
- With `browsers = []` in `scratchcrew.toml`, `scratchcrew up` starts only the search container. The web tools then read pages without a browser, and you need no graphics card.
- The `X-Scratchcrew-Agent` header names the agent. An agent gets one browser at a time, so two agents never share a page. An idle browser goes to the next agent after a few minutes.
- If `spoof_webgl` is on, a script of a page can still see the real card, and a site can find this difference.

### Watch a browser

Open `http://127.0.0.1:6081` for the first browser and `http://127.0.0.1:6082` for the second. Use the user name `node` and any password. The ports are open to this computer only, so each local user and program can connect.

### A page that asks you to prove that you are human

When a browser shows a challenge, scratchcrew holds that browser for a person. You get a desktop notice with the viewer address, and a line in the log of `scratchcrew serve`. The agent gets a message that a person must solve the challenge. The browser stays reserved for this agent.

1. Open the viewer address from the notice.
2. Solve the task on the page.
3. The agent calls `browser_snapshot` or `web_fetch` again.

The browser profile keeps the cookies, so the same site works afterwards. If you do not want the desktop notice, set `notify = false`.

### Test your own app in the browser

1. Start your app on the address `0.0.0.0`.
2. Add `allow_hosts = ["host.containers.internal"]` to `scratchcrew.toml`.
3. Restart `scratchcrew serve`.
4. Let the agent open `http://host.containers.internal:PORT`.

A server on `0.0.0.0` is also open to your local network. By default, scratchcrew refuses private addresses that an agent asks for.

### Add a browser

1. Copy the `browser-2` block in `deploy/compose.yml` with new ports, a new network and a new profile volume. `ALLOWED_HOSTS` names the first of the two ports, so change it too. Add the name of the new block to `deploy/compose.podman.yml` or `deploy/compose.docker.yml`, for the program that you use.
2. Add the browser to `scratchcrew.toml`. The list replaces the default list, so name all browsers:

   ```toml
   browsers = [
     { mcp = "http://127.0.0.1:8941/mcp", viewer = "http://127.0.0.1:6081" },
     { mcp = "http://127.0.0.1:8942/mcp", viewer = "http://127.0.0.1:6082" },
     { mcp = "http://127.0.0.1:8943/mcp", viewer = "http://127.0.0.1:6083" },
   ]
   ```

3. Run `scratchcrew up`, and restart `scratchcrew serve`.

## When the web does not answer

A computer can have no network, or a filter or a proxy (a program that sends requests on for a client) can close the web. Then each web tool fails, whatever address or search it gets. scratchcrew notices this by itself, so you do not have to set anything.

- `web_fetch` counts the failures in a row. Three different sites can fail in the same way: the same status with the same page, a host name that does not resolve, a refused connection, no answer in time, or another failure of the connection. Then the way to the web counts as closed. Real sites that refuse a client give pages that differ from site to site, so they do not close it.
- `web_search` counts in the same way for its search server, by different searches.
- While a tool counts as closed, it answers at once. The answer names the cause and the sources on this computer. `code_index` of a web address answers at once too.
- A filter can close some sites and let others through. So a site that answered before, while `scratchcrew serve` runs, still gets its calls while the tool counts as closed. The answer of the tool names such sites. A site that then fails with the same cause loses this right.
- A few minutes after the last failure, one call tries again. A call that reaches a new site ends the closed state at once.
- Shortly before that time runs out, `scratchcrew serve` asks one more time the web address that failed last. That is an address that a worker asked for, not a fixed site. If it fails in the same way, the way stays closed for the next few minutes, also when no worker tries. If it answers, the way is open again at once.
- This rule has a limit: if the filter allows a site that no call reached yet, a call to that site gets the closed answer until the next try. This can take a few minutes.
- A worker that starts while a tool counts as closed reads this in its first message, with the cause. So it does not try the tool. Each of its helpers reads the same section at the start of its instructions. The check of the search server at the start of each worker counts too.
- The other ways to the web obey the same rule. Each of them asks nothing while the way is closed for its site:

| Tool or program | Counts for the rule | Obeys the rule |
|---|---|---|
| `web_fetch` | Yes | Yes |
| `web_search` | Yes, for the search server | Yes |
| `code_index` of a web address | Yes: after git fails, the server asks the same address once over HTTP, and that answer counts | Yes |
| `code_index` of a library, and the code index at the start of a worker | No | Yes: a download from a registry stops at once, and a library on this computer still comes in. A build tool runs offline or not at all, and no installer runs, as [the providers](providers.md#libraries-from-a-package-registry) say. scratchcrew leaves out a hint to download, such as a command of the build tool. |
| `docs_search`, with its downloads of documentation and its questions to context7 | No | Yes |
| `browser_navigate` and other browser tools that open an address | No | Yes |
| A command in the shell, such as a download | No | scratchcrew does not stop it. While the way is closed, a command whose output shows a failed request gets a note that says why, and that names the sources on this computer. A sign is a text of `worker/web-signs.toml`, or the status of the closed way in the output of a command that names a web address. |

Only `web_fetch`, `web_search` and `code_index` of a web address count, because only they see the typed cause of a failure and the site of each call. The others fail in their own words, such as the output of a registry in another process.

## Risks

- Web pages can contain instructions that try to steer an agent. scratchcrew marks the text that `web_search`, `web_fetch` and the browser tools give as untrusted. The pages that `docs_search` gives have no such mark.
- The browser containers do not have your folders. They can reach your network and the apps on this computer.
- The settings `browser_sandbox = false` and `site_isolation = false` remove safety walls of Chromium. A hostile page that breaks the browser can then control its container, saved logins and network access.
- scratchcrew does not control the requests that a page makes itself.

## The web cache

Workers also run `curl`, `pip`, `npm`, `git` and similar programs in their shell. These programs do not use the tools above, and workers that run at the same time often fetch the same files again and again.

The web cache is an HTTP proxy in `scratchcrew serve`. It keeps a copy of public answers on disk, so the second worker gets the file from the disk. It is off by default.

To turn it on, add this table to `scratchcrew.toml` and restart `scratchcrew serve`:

```toml
[web_cache]
enabled = true
```

The other settings are in [configuration](configuration.md#web_cache). Workers that start after the restart use the proxy.

### What it does

- On first use, it makes a certificate authority (CA) for this computer. A CA is a key that signs certificates. scratchcrew writes the key into its state folder, where only the owner can read it, and never into a repository.
- It writes a CA bundle with the certificates that this computer trusts, and the new CA. `scratchcrew delegate` gives each worker the proxy and the bundle through the usual variables, such as `HTTPS_PROXY` and `SSL_CERT_FILE`.
- For an HTTPS request, the proxy opens the connection with a certificate that its CA signs. It reads the request, answers from the disk or asks the site, and sends the answer back.
- It stores an answer only if the request is a plain `GET` without `Authorization`, `Cookie`, `Range` or conditions, and the site does not forbid it with `no-store`, `private` or `no-cache`. It does not store a body larger than `max_entry_mb`.
- It keeps an answer for `max_age_hours`. It does not follow `max-age` of the site, so a file that changes within a day can come from the cache in its old form.
- It refuses a request to the computer that it runs on: `localhost` and each address of the computer in your network. The proxy runs outside the network of the workers, so a request that it passes on reaches the services of your computer. A worker reaches a service that it started itself without the proxy. It reaches a service of your computer only at `localhost`, and only if the setting `host_ports` names its port.
- It passes on requests to other private addresses of your network and to model servers on other computers, and every request that is not a `GET`, and stores nothing of them.
- Java, Gradle and Maven go to the web directly. The JDK reads its proxy and its certificates from other places.
- It refuses a download of library code by `curl`, `wget` or a script, with a note that names the `code_index` call. A worker that reads files one by one sees few of them, and the index holds all of them. `refuse_source_downloads = false` turns this off.

`scratchcrew dash` shows the hits and misses of the cache. See [monitoring](monitoring.md).

### The security trade-off

With the web cache on, the workers trust a CA whose key is on this computer. Think about these points:

- A person or program that reads the key can make a certificate for any site that the workers trust. Protect your user account as you protect the token of scratchcrew.
- The workers trust this CA only through their variables. Your browser and your other programs do not trust it.
- The proxy sees the full text of each HTTPS request that it opens. It stores only answers to requests without a login or a cookie.
- Unlike `web_fetch`, the proxy does not mark web text as untrusted. A file that a worker downloads with `curl` can contain instructions for the model, with or without the cache.
- Keep the proxy on `127.0.0.1`. On another address, other computers can use it as an open proxy.
- A client that reads `HTTPS_PROXY` but not the bundle fails with a certificate error. It needs its own setting for the bundle, or `NO_PROXY=*` for the one command.
- The proxy connects to each site directly. In a network that allows the web only through another proxy, leave the cache off.
