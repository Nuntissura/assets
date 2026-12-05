# Packet flow

Board rules for work packets, written as an adapter over the `taskboard` asset. A work packet is one record with a status, a next step and a few optional fields; this library says which moves are allowed and which fields a move writes. It reads no files, has no clock and knows no YAML: the host loads and saves the record and passes the current time.

`taskboard` is used exactly as published and is never changed from here. Its three statuses and its text limits stay the base contract. `taskboard_status(status)` gives the `taskboard` word for each of the seven packet statuses (`planned` is `todo`; `active`, `review`, `blocked` and `parked` are `in_progress`; `done` and `abandoned` are `done`), so a packet can be shown by anything that speaks `taskboard`. `check_title` and `check_text` apply the `taskboard` title and long-text rules.

**Statuses.** `Status` has seven values in board order (`ORDER`): `planned`, `active`, `review`, `blocked`, `parked`, `done`, `abandoned`. `Status::parse` accepts those exact lower-case words only. `label()` is the column name; `review` is shown as "Your turn".

**Moves.** `check_move(&Current, &MoveInput)` returns the field edits to write, or a refusal in plain words. Nothing is written on a refusal. Each edit is `(key, Some(text))` to set or `(key, None)` to clear; at most one edit per key; `rank` is a decimal integer in text. The host adds `updated`.

- `done` needs `verdict` `pass` or `fail`.
- `abandoned` needs `reason`; it writes `verdict: fail` and `next: "Abandoned: <reason>"`.
- `review` needs `ask`; `blocked` needs `blocker`; `parked` needs a next step, given or already present.
- Any move may carry `next`. Leaving `review` clears `ask`, leaving `blocked` clears `blocker`, leaving `done` or `abandoned` clears `verdict`.
- A move to the same status only changes `rank` or `next`; with neither it is refused.
- A current status outside the seven can be moved out of, never into.
- Every text a move writes keeps to the `taskboard` long-text limit of 20000 bytes.

**Card order.** `rank_between(above, below)` gives a rank for a card dropped between two neighbours, in steps of `RANK_STEP` (1000); `None` means there is no room and the column needs `renumber(count)`. `column_order` sorts ranked cards first by rank, then unranked cards newest `updated` first.

**Checkout.** `lease_state(claimed_by, claim_expires, now)` is `Free`, `Held` or `Stale`. `check_claim` lets anyone take a free card, only the holder renew a held one, and only the old holder or `OPERATOR` take a stale one. `check_release` allows the holder or `OPERATOR`. `claim_expiry(now, minutes)` formats the end time; `DEFAULT_CHECKOUT_MINUTES` is 60. Times are RFC 3339; `parse_rfc3339` and `format_rfc3339_utc` are included so hosts need no date library.

`tests/rules.rs` shows every rule with inputs and results. Run `cargo test --locked` from this folder. Hosts pin the Git revision; the `taskboard` revision comes with it.
