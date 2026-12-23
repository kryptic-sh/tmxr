# Ask the terminal more outside Windows Terminal

2026-11-13

Outside Windows Terminal the Windows client reads key records and its probe asks
only for synchronized updates and the terminal's colours (the owner,
2026-11-13). Answers come back as records ttyr reads as bytes, so more could be
asked: the colour scheme (mode 2031, `#{client_theme}`) and later colour queries
(`TerminalInfo::colour_answers` stays false, so a pane's OSC 4 queries and
repeated OSC 10 / 11 are not sent on). Not tried by hand behind Alacritty, VS
Code or Windows 10's conhost; a console that answers no DA1 makes each attach
wait `PROBE_WAIT`.
