# Size a clientless session's preview to the viewer

2026-11-10

Asked by the owner: the preview "should render at the current viewport size when
it's the last client connected". A window takes its size from the clients of the
sessions holding it (`window_client_size` in `server/attach.rs`); with none it
keeps its size, as tmux's. So a session whose smaller client left stays small,
and the picker (`render::shown`) draws it cropped or padded in a larger client.
Checked on a live server (2026-11-10): sessions with no client still at 112x27
and 112x57, so the client had gone; whether an abandoned client can linger was
not tested by closing a terminal.

- (a) Count the previewing client as the session's client, resizing its windows:
  programs redraw at its size, and switching needs no resize.
- (b) Only draw at its size: programs do not redraw, so the preview stays
  cropped or padded.

Recommendation: (a), which the owner's wording reads as.
