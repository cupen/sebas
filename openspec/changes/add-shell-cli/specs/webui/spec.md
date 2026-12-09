# Spec Delta

## ADDED Requirements

### Requirement: Session detail can be read without focusing

`GET /api/sessions/{key}` SHALL accept an optional `focus` query parameter. When it is `0`, a successful read SHALL NOT change the focused-session pointer; when it is absent, the read SHALL keep focusing the session as before; any other value SHALL be rejected with 400 rather than silently ignored.

#### Scenario: focus=0 leaves the pointer alone

- **WHEN** a client reads a session's detail with `focus=0` while another session is focused
- **THEN** the payload is returned in full and the focused-session pointer is unchanged

#### Scenario: absent parameter keeps focusing

- **WHEN** a client reads a session's detail without the `focus` parameter
- **THEN** the session becomes focused, as before this change

#### Scenario: invalid parameter is a typed rejection

- **WHEN** a client reads a session's detail with `focus=maybe`
- **THEN** the response is 400 with an error message, and the focused-session pointer is unchanged
