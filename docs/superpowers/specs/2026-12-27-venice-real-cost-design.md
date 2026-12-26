# What a Venice call really cost

OpenRouter's response carries the amount it charged, and it is stored in
`engine.llm_generations.usage.cost`. Venice's carries none: its amounts are only in
its billing ledger, which an admin key reads.

## What it does

With `VENICE_ADMIN_API_KEY` set, a background task fills in the amounts:

- It wakes at start and then every hour.
- It looks for rows without `usage.cost`, between 7 days and 10 minutes old. A
  bring-your-own-key row is never one of them. None: it calls nobody.
- It reads `GET https://api.venice.ai/api/v1/billing/usage-history` from an hour before
  the oldest such row, page by page.
- A ledger entry names the request it belongs to, and that id is the row's
  `generation_id`. A call has several entries (input, cached input, output): they are
  added up.
- It writes two keys into the row's `usage`:

  | Key | What it holds |
  |---|---|
  | `cost` | the call's total in USD, where OpenRouter's is; DIEM and credits count 1:1 |
  | `billed` | the amount per ledger currency: `{"USD": 0.0012}`, `{"DIEM": 0.0012}` |

- A row that has a `cost` is never written again.

The 10 minutes let every entry of a call land before the row is priced. A ledger read
that fails on any page writes nothing, and the next hour tries again.

Without the key the task does not start. There is no migration and no other setting.

## What it does not do

- The `done` frame and the log line are sent before the amount is known, and carry none.
- A failed call that returned no id has no row, so its charge appears nowhere.
- Image entries carry no request id and are skipped.
- OpenRouter needs no management key: its amount is already the one charged.

## Tests

- The ledger client: entries of one request add up, entries without a request are
  skipped, a second page is asked with the cursor alone, a refused key and a failed
  second page are errors.
- The store: which rows count as unpriced, the merge into `usage`, a priced row left
  alone, an id with no row.
- One round end to end, with nothing to price and with a failing ledger.
