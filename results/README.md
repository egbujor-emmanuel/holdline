# What the trials said

The whole output of the last run of each trial, of `speed`, `cost` and of `server_lost` at virtax's default `dead_after` of 30 s. Nothing is left out or changed, but for `moves-and-cost.log`: six live moves back and forth, and of three more rounds of `cost` the lines with its figures. The figures in the main README are from these files.

The first number on each line is the seconds since the trial began. `own` has Holdline's label or labels, `shared` is virtax as it is. A trial ends in `PASSED` or `FAILED`. Below that, or above it, stands what the agent on the server in question wrote in its log meanwhile.

`status.txt` is `sudo holdline status` on a worker, just before the power is cut in `server_lost`.
