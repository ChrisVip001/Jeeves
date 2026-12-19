# Todo HTTP Service Specification

Implement `server.py` using the Python standard library only.

## Startup

`python3 server.py --port PORT --data FILE`

- `PORT` may be 0 (choose a free port).
- Before serving, print exactly one line `PORT=<actual_port>` to stdout and
  flush; put any other logs on stderr.
- Load existing state from `--data FILE` if it exists and is non-empty,
  otherwise start empty. Persist state to that file after every successful
  mutation via a temp file + `os.replace` in the same directory.
- Ids are positive integers starting at 1, never reused, and survive restarts.
- Use `ThreadingHTTPServer` with a lock so concurrent mutations are safe.

## Endpoints

All responses are JSON (`Content-Type: application/json`) except 204 responses.
Error responses are a JSON object with a non-empty `"error"` string.

- `GET /health` -> 200 `{"status": "ok"}`
- `GET /todos` -> 200 list of todo objects sorted by id ascending.
  Optional query `done=true` or `done=false` filters by done state; any other
  `done` value -> 400.
- `POST /todos` body object:
  - `title`: required string; strip whitespace; must be non-empty and <= 100 chars.
  - `tags`: optional list of strings; each stripped and non-empty; duplicates
    removed preserving first occurrence; default `[]`.
  - Unknown fields -> 400. Invalid JSON/body/types -> 400.
  - Returns 201 with `{"id", "title", "tags", "done": false}`.
- `GET /todos/<id>` -> 200 todo or 404 error.
- `PATCH /todos/<id>` body object with at least one of `title`, `tags`, `done`
  (`done` must be a bool). Same validation as POST; unknown fields or empty
  object -> 400. Must be atomic: on error leave the todo unchanged. Returns
  200 updated todo, or 404 if missing.
- `DELETE /todos/<id>` -> 204 with empty body, or 404 error.
- Unknown paths -> 404 JSON error. Known paths with unsupported methods ->
  405 JSON error.

## Todo object

`{"id": int, "title": str, "tags": [str], "done": bool}`.

Do not modify `tests/test_server.py`. Run the tests and reply with only DONE.
