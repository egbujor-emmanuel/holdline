# What the trials said

The whole output of every trial of [one run on GitHub's machines](https://github.com/egbujor-emmanuel/holdline/actions/runs/52632958402) at commit 1292b86, and of `speed` and `cost`. `<trial>-<n>.log` is the n-th time. A trial that GitHub gave an AMD computer ended before it began, for the reason in [the workflow](../.github/workflows/trials.yml), and was given another. Nothing else is left out or changed, and every figure in the main README is worked out from these files.

The first number on each line is the seconds since the trial began. `own` has Holdline's label or labels, `shared` is virtax as it is. A trial ends in `PASSED` or `FAILED`. Below that, or above it, stands what the agent on the server in question wrote in its log meanwhile.

## `final`

The whole output of [the run on the code as it is now](https://github.com/egbujor-emmanuel/holdline/actions/runs/52710527598), at commit 414bf21: every trial three times over, in the same way. It came after a last review of the code, whose findings are corrected in 326c3c0. `called_off` is new since then: virtax calls a live move off after it has turned the packets to the other server. On the code before the correction [the same trial](https://github.com/egbujor-emmanuel/holdline/actions/runs/52707443787) lost two connections of six when the server failed afterwards.

The same code went through every trial once on virtax 0.1.27: [that run](https://github.com/egbujor-emmanuel/holdline/actions/runs/52710688320), with its logs in [`virtax-0.1.27`](virtax-0.1.27).

## `in_a_row`

`server_lost`, begun 160 times: ten in a row on each of 16 Intel computers of GitHub's. `server_lost-<computer>-<k>.log`. Computers 1 to 6 are from [run 52647588860](https://github.com/egbujor-emmanuel/holdline/actions/runs/52647588860), 7 to 16 from [run 52654302366](https://github.com/egbujor-emmanuel/holdline/actions/runs/52654302366). These are all that began on an Intel computer in the two runs. In 158 the power was cut, and they end in `PASSED`. In `4-7` and `14-8` one of the two machines never got its connections open, so no power was cut. After `4-7` the trial was changed to look into a slow start, which is why only `14-8` says what happened: the program in `own` ended by `SIGSEGV`.

## `starts`

Is that crash Holdline's? [Run 52687890963](https://github.com/egbujor-emmanuel/holdline/actions/runs/52687890963), at [this commit of a branch](https://github.com/egbujor-emmanuel/holdline/blob/f0df356/try/starts.py), looked only at starts, on four computers with the processor both misses were on. Before each round the power of worker-0 is cut, and once it is back two machines start there: `plain` has no label, and beside it is `kept`, with Holdline's, or `points`, of which the script itself has virtax take points without a pause.

| | Started | Program crashed | Runs, but opened no connection in 90 s |
|---|---|---|---|
| `plain` | 240 | 3 | 1 |
| `kept` | 120 | 0 | 0 |
| `points` | 118 | 0 | 11 |

Holdline's agent ran on these servers, but had nothing to do with the plain machines. Without the power cuts before, 1,528 starts in two earlier runs had no crash; 56 of the 520 `points` among them never got a connection open either.
