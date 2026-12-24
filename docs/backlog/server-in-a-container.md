# A server in a container refuses clients from outside it

2026-12-24

On Linux, someone who runs the server inside a container, shares its socket out
and attaches from the host cannot get in: the server hangs up, and its log says
it "could not tell who connected". 0.21.1 does it too. The other way round
works: a client inside a container reaches a server on the host.

A fix has to be designed; none is chosen. Found by reading, not run.
