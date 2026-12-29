# Five minutes

The first three steps need only a browser. For the rest you need one Linux computer with `/dev/kvm`: `sudo try/run.sh up` makes the five servers on it once, in about ten minutes.

| Time | Do this | What it shows |
|---|---|---|
| 0:00 | Watch the picture at the top of the [README](README.md) | Two machines on one server. The power is cut. One loses its six connections, the other keeps them |
| 0:20 | Open [the runs on GitHub](https://github.com/egbujor-emmanuel/holdline/actions/workflows/trials.yml) and pick one | The same, on GitHub's computers, from nothing: virtax by its own installer, Holdline on top, and the faults |
| 1:00 | Read [`programs/src/hold.rs`](programs/src/hold.rs) and [`agent/src/keep.rs`](agent/src/keep.rs) | Why nothing is said before it is safe: a packet waits at the tap until a virtax point covers it |
| 2:00 | `sudo try/run.sh server_lost` | Under a minute. Both machines check every byte. The server under them loses power |
| 3:00 | `sudo try/run.sh cut_off` | The server is cut off and runs on, so there are two of the machine. Counted on that server itself: what the old one says is held, and none of it leaves |
| 4:00 | `sudo try/run.sh rough stopped` | The agent that rescues the machine is killed between two steps, and another finishes it |
| 4:45 | Read [`agent/src/takeover.rs`](agent/src/takeover.rs) | The plan on the point, its seal, and each step that can be done twice |

What is judged, and where to see it, is at the end of the [README](README.md#for-judges).
