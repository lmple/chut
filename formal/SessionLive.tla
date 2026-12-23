---- MODULE SessionLive ----
\* Liveness of the session: on a channel that loses messages, but not all of them
\* forever, both sides end up in the same session and epoch again.
\*
\* Session.tla lets the attacker deliver any message ever sent, but promises
\* nothing. Here air also holds the copies on their way, one per slot, which can be
\* lost and must then be sent again. The attacker can still replay everything.
EXTENDS Session

CONSTANT
  MaxWhims  \* start commands that no user needed to run

VARIABLES
  air,      \* air["A"], air["B"]: a control message; air["ack"]: an acknowledgement
  whims

liveVars == <<vars, air, whims>>

LiveInit ==
  /\ Init
  /\ air = [slot \in {"A", "B", "ack"} |-> NoMsg]
  /\ whims = 0

\* p's user must run start: p has no session, the other user has started, or the two
\* sides hold different sessions. A user learns the last from the other user. If B is
\* already in the session that A is waiting to have confirmed, nobody has to.
Needed(p) ==
  LET a == mem["A"]
      b == mem["B"]
  IN
  /\ ~mem[p].starting
  /\ IF p = "A" THEN \/ a.cur = NoSession \/ b.starting \/ a.cur.gid # b.cur.gid
     ELSE \/ b.cur = NoSession
          \/ b.cur.gid # (IF a.starting THEN a.next.gid ELSE a.cur.gid)

Start(p) == IF p = "A" THEN StartA ELSE StartB

NeededStart(p) == Needed(p) /\ Start(p) /\ UNCHANGED <<air, whims>>
Whim(p) ==
  /\ ~Needed(p) /\ whims < MaxWhims
  /\ Start(p)
  /\ whims' = whims + 1
  /\ UNCHANGED air

\* Sending again only matters once the last copy is gone.
Resend(p) ==
  /\ Bug = "no resend" => mem[p].out \notin net
  /\ SendControl(p)
  /\ air' = [air EXCEPT ![p] = mem[p].out]
  /\ UNCHANGED whims

SendAck ==
  \E m \in unsent["B"] :
    /\ m.chat = 0
    /\ net' = net \cup {m}
    /\ unsent' = [unsent EXCEPT !["B"] = @ \ {m}]
    /\ air' = [air EXCEPT !["ack"] = m]
    /\ UNCHANGED <<mem, saved, queue, asked, installs, shown, clock, count, whims>>

LoseCopy(slot) ==
  /\ air[slot] # NoMsg
  /\ air' = [air EXCEPT ![slot] = NoMsg]
  /\ UNCHANGED <<vars, whims>>

Arrive(slot) ==
  LET m == air[slot] IN
  /\ m # NoMsg
  /\ CASE slot = "A" -> ReceiveWelcome(m) \/ ReceiveCommit(m) \/ ReceiveRepeated(m)
       [] slot = "B" -> ReceiveOffer(m) \/ ReceiveUpdate(m)
       [] slot = "ack" -> ReceiveApp("A", m)
  /\ air' = [air EXCEPT ![slot] = NoMsg]
  /\ UNCHANGED whims

Others ==
  /\ \/ Propose \/ Receive \/ Rekey("A")
     \/ RedoA \/ RedoB
     \/ \E p \in Peers : Crash(p) \/ Lose(p) \/ Expire(p)
  /\ UNCHANGED <<air, whims>>

LiveNext ==
  \/ SendAck \/ Others
  \/ \E p \in Peers : NeededStart(p) \/ Whim(p) \/ Resend(p)
  \/ \E slot \in {"A", "B", "ack"} : LoseCopy(slot) \/ Arrive(slot)

\* Helpers keep working and needed start commands are run in the end. A message that
\* is on its way again and again arrives in the end.
Fairness ==
  /\ WF_liveVars(SendAck)
  /\ \A p \in Peers : WF_liveVars(NeededStart(p)) /\ WF_liveVars(Resend(p))
  /\ \A slot \in {"A", "B", "ack"} : SF_liveVars(Arrive(slot))

LiveSpec == LiveInit /\ [][LiveNext]_liveVars /\ Fairness

\* Crashes, losses, updates, unneeded starts and expiries are bounded, so they stop at
\* some point. From then on nothing may keep the two sides apart.
Convergence == []<>InSync
====
