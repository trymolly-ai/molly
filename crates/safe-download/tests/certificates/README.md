Certificates for `tests/client.rs`, made once and kept. `authority.crt` signed `good.der`,
`other-name.der` (for somewhere.example) and `expired.der` (ended in 2021). Another authority signed
`stranger.der`. All four use `key.der`. Nothing but these tests trusts or uses any of them.
