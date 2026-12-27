# Web search in a chat reply

A 1:1 text reply may look something up on the web before it is written, when the caller
asks for it on that turn and the deployment has turned it on for the endpoint that serves
the reply. The search is the provider's own: OpenRouter's server tool or Venice's search
parameters. The engine fetches no page.

## 1. The request

`web_search: true` on `POST /comp/chat/{session_id}/message/stream` and `/message/async`.
Default `false`. It lets the reply search; the model decides whether this message needs
it. Nothing is refused on account of it: where a search is not possible the turn runs
without one.

- The async route keeps it with the turn's other parameters. A burst of messages answered
  together takes the newest one's.
- A group session, a voice turn, a message she sends unprompted and an image edit do not
  read it.
- A persona whose world has no internet does not search: the worlds are those the event
  `at_internet_cafe_together` fits.

## 2. The deployment

`web_search` on a `[providers]` entry. An endpoint without it never searches.

```toml
[providers.openrouter]
web_search = "exa"        # the engine of OpenRouter's search tool

[providers.venice]
chat = "https://api.venice.ai/api/v1/chat/completions"
web_search = "venice"     # this endpoint takes Venice's search parameters
```

- On `openrouter`: `auto`, `native`, `exa`, `firecrawl`, `parallel` or `perplexity`.
  `auto` and `native` use a model's own search where it has one, at that model's price.
- On any other entry: `venice`, and the entry needs a `chat` URL.
- Any other value refuses to boot.
- A BYOK hop never searches: an end user's endpoint has no such setting.

## 3. What goes on the wire

Added after the body rules are merged, only for a request that searches.

OpenRouter: one item appended to `tools` (kept if a rule set some).

```json
{"type": "openrouter:web_search",
 "parameters": {"engine": "exa", "max_results": 3, "max_total_results": 3}}
```

Venice: three keys inside `venice_parameters`, beside the ones a rule set.

```json
{"enable_web_search": "auto", "enable_web_citations": false,
 "include_search_results_in_stream": true}
```

The hop's system prompt ends with (before the inline softening instruction, if any):

> [联网]
> 你可以上网查。只有不查就答不上来的事才查。查到的用你自己的话说，不念链接，不列来源。

A hop that does not search has neither the parameters nor the line.

A model with no tool support answers OpenRouter's tool with HTTP 404. The same model is then
asked once more without the search and without the line; only if that fails does the chain
advance. The first answer is not recorded as a failure.

## 4. Sources

OpenRouter sends them as `delta.annotations` (`url_citation`), Venice as
`venice_parameters.web_search_citations`. The engine keeps `title` and `url` of each,
drops anything that is not an `http` or `https` URL, and one URL once. A title is cut to
200 characters and loses its control characters. Page text is neither stored nor sent on.

- Stored on the served reply's row: `metadata.sources`, `[{"title": …, "url": …}]`. No key
  when there are none. A superseded attempt and an empty reply store none.
- Stream: a `sources` frame, `{"type": "sources", "message_id": …, "sources": […]}`, right
  before that message's `done`; a replay sends it too.
- History: `sources` on the entry, omitted when there are none. This is where a client of
  the async route reads them.

The sources are what the search returned, which is not a claim that the reply used each.

## 5. Cost

Both providers include the search in the amount of the call, so it is in `usage.cost` of the
`engine.llm_generations` row. No migration.

## 6. Tests

Wire: each provider's parameters, with and without rules, and nothing on an endpoint
without the setting. Stream: sources from either provider, wherever in the stream they
come. Turn: line and tool only when asked for; the 404 retry; sources on the row, in the
frame, in the replay and in history; a world without the internet. Config: values accepted
and refused.
