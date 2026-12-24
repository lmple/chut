---- MODULE Session ----
\* The chut session: starting, chat, key updates and commits between two peers
\* over a channel the attacker controls. See formal/README.md for what is left out.
\*
\* MLS is ideal: a message is accepted only by someone who holds the keys of the
\* epoch it was made in, and an epoch is identified by the commits that led to it.
EXTENDS Naturals, Sequences, FiniteSets

CONSTANTS
  MaxStarts,   \* start commands per user
  MaxChats,    \* chat messages, both users together
  MaxRekeys,   \* key updates begun, both sides together
  MaxQueue,    \* chat messages a peer queues
  MaxForged,   \* highest number the attacker puts in a message it invents
  MaxCrashes,  \* crashes, both sides together
  MaxLosses,   \* losses of all session state, both sides together
  MaxRepairs,  \* offers and Welcomes that expire or are replaced, both sides together
  Bug          \* a deliberate defect, or "none"

VARIABLES
  mem,      \* mem[p]: the session state of p's helper
  saved,    \* saved[p]: the same, on disk
  queue,    \* queue[p]: chat not encrypted yet
  unsent,   \* unsent[p]: encrypted messages not handed to IRC yet
  net,      \* every message ever sent; the attacker delivers any, at any time
  asked,    \* asked[p]: start commands p's user has run
  installs, \* installs[p]: sessions p has installed
  shown,    \* shown[p][c]: how often p showed chat c
  clock,    \* creation time of B's newest offer
  count     \* how many of each thing exist, to number them and bound the model

vars == <<mem, saved, queue, unsent, net, asked, installs, shown, clock, count>>

Peers == {"A", "B"}
Other(p) == IF p = "A" THEN "B" ELSE "A"
Attacker == "X"

-----------------------------------------------------------------------------
\* Messages. All have the same fields, so that TLC can compare them.
\*   offer    n: creation time
\*   welcome  gid: the new session, ref: the offer it answers
\*   update   gid, hist: the epoch it was made in, n: its number
\*   commit   gid, hist: the epoch it ends, n: its number, ref: the update or 0
\*   app      gid, hist: the epoch, n: the sender's message counter, chat: 0 for
\*            an acknowledgement, otherwise the number of the chat message
\*   plain    unencrypted chat, which must never exist
\* ok is FALSE when authentication fails.

NoMsg == [type |-> "none", ok |-> TRUE, by |-> "none", gid |-> 0,
          hist |-> <<>>, n |-> 0, ref |-> 0, chat |-> 0]

Offer(t) == [NoMsg EXCEPT !.type = "offer", !.by = "B", !.n = t]
Welcome(g, t) == [NoMsg EXCEPT !.type = "welcome", !.by = "A", !.gid = g, !.ref = t]
Update(s, n) ==
  [NoMsg EXCEPT !.type = "update", !.by = "B", !.gid = s.gid, !.hist = s.hist, !.n = n]
Commit(p, s, n, ref) ==
  [NoMsg EXCEPT !.type = "commit", !.by = p, !.gid = s.gid, !.hist = s.hist,
                !.n = n, !.ref = ref]
App(p, s, c) ==
  [NoMsg EXCEPT !.type = "app", !.by = p, !.gid = s.gid, !.hist = s.hist,
                !.n = s.sent + 1, !.chat = c]
\* B's acknowledgement is always its first message in a session or epoch.
Ack(s) == App("B", [s EXCEPT !.sent = 0], 0)
Plain(p, c) == [NoMsg EXCEPT !.type = "plain", !.by = p, !.chat = c]

\* What the attacker can deliver to p besides the messages in net: damaged copies,
\* messages it makes up, and messages it signs correctly with its own key.
Forged(p) ==
  {[m EXCEPT !.ok = FALSE] : m \in net}
  \cup {[NoMsg EXCEPT !.type = "app", !.ok = FALSE, !.by = Other(p),
                      !.gid = mem[p].cur.gid, !.hist = mem[p].cur.hist, !.n = n]
        : n \in 1..MaxForged}
  \cup {[Offer(t) EXCEPT !.by = Attacker] : t \in 1..MaxForged}
  \cup {[Welcome(MaxForged + 100, mem[p].offer) EXCEPT !.by = Attacker]}

-----------------------------------------------------------------------------
\* Sessions. hist is the sequence of commits since the session began, so it
\* identifies the epoch and the group state. Keys of one past epoch are kept.

NoSession == [gid |-> 0, peer |-> "none", hist |-> <<>>, sent |-> 0,
              rcvd |-> {}, rcvdPast |-> {}]
NewSession(g, peer) == [NoSession EXCEPT !.gid = g, !.peer = peer]
NextEpoch(s, n) ==
  [s EXCEPT !.hist = Append(@, n), !.sent = 0, !.rcvd = {}, !.rcvdPast = s.rcvd]
Sent(s) == [s EXCEPT !.sent = @ + 1]
PastHist(s) == SubSeq(s.hist, 1, Len(s.hist) - 1)

Fresh == [
  starting |-> FALSE,     \* the user's start command has not led to a session yet
  offer    |-> 0,         \* B: the offer waiting for a Welcome
  answered |-> 0,         \* A: the newest offer answered so far
  again    |-> FALSE,     \* A: that answer expired, so the offer may be answered again
  cur      |-> NoSession, \* the installed session
  next     |-> NoSession, \* A: the session B has not confirmed yet
  out      |-> NoMsg,     \* the control message waiting for confirmation
  last     |-> NoMsg,     \* B: the control message accepted last
  held     |-> NoMsg      \* the update or commit that waits while a start command is open
]

Init ==
  /\ mem = [p \in Peers |-> Fresh]
  /\ saved = mem
  /\ queue = [p \in Peers |-> <<>>]
  /\ unsent = [p \in Peers |-> {}]
  /\ net = {}
  /\ asked = [p \in Peers |-> 0]
  /\ installs = [p \in Peers |-> 0]
  /\ shown = [p \in Peers |-> [c \in 1..MaxChats |-> 0]]
  /\ clock = 0
  /\ count = [gid |-> 0, update |-> 0, commit |-> 0, chat |-> 0, rekey |-> 0,
              reacked |-> 0, crash |-> 0, lossA |-> 0, lossB |-> 0, cut |-> 0,
              expire |-> 0, redoA |-> 0, redoB |-> 0, back |-> NoMsg]

SameEpoch(s, t) == s.gid = t.gid /\ s.hist = t.hist

\* Changes p's state in memory and on disk in one step. Two of the defects save
\* later, or save everything but the counter of sent messages.
Save(p, s) ==
  /\ mem' = [mem EXCEPT ![p] = s]
  /\ saved' = CASE Bug = "send first" -> saved
              [] Bug = "counter not saved" ->
                   [saved EXCEPT ![p] =
                     [s EXCEPT !.cur.sent = IF SameEpoch(s.cur, saved[p].cur)
                                            THEN saved[p].cur.sent ELSE 0]]
              [] OTHER -> [saved EXCEPT ![p] = s]

Later(p, m) == unsent' = [unsent EXCEPT ![p] = @ \cup {m}]

\* No chat is sent while a control message or a start command is open.
Paused(p) == mem[p].starting \/ mem[p].out # NoMsg

Authentic(p, m) == m.ok /\ (m.by = Other(p) \/ Bug = "no pin check")

-----------------------------------------------------------------------------
\* What the users do.

\* An update or commit that waits is set aside. If the start command expires, the old
\* session goes on, and without it that session would be broken.
Aside(p) == IF Bug = "update dropped" THEN NoMsg ELSE mem[p].out

StartA ==
  /\ asked["A"] < MaxStarts
  /\ ~mem["A"].starting
  /\ Save("A", [mem["A"] EXCEPT !.starting = TRUE, !.out = NoMsg,
                                !.held = Aside("A")])
  /\ asked' = [asked EXCEPT !["A"] = @ + 1]
  /\ UNCHANGED <<queue, unsent, net, installs, shown, clock, count>>

StartB ==
  /\ asked["B"] < MaxStarts
  /\ ~mem["B"].starting
  /\ clock' = clock + 1
  /\ Save("B", [mem["B"] EXCEPT !.starting = TRUE, !.offer = clock',
                                !.out = Offer(clock'), !.held = Aside("B")])
  /\ asked' = [asked EXCEPT !["B"] = @ + 1]
  /\ UNCHANGED <<queue, unsent, net, installs, shown, count>>

\* The user runs start again although an offer or Welcome is waiting, and it can no
\* longer succeed: the clock or the PSK was wrong. The model allows this at any time,
\* so it does not need to know the reason. It is not a new consent: asked stays.

RepairsLeft == count.expire + count.redoA + count.redoB < MaxRepairs

\* B replaces its waiting offer.
RedoB ==
  /\ RepairsLeft
  /\ mem["B"].out.type = "offer" \/ Bug = "redo without start"
  /\ clock' = clock + 1
  /\ Save("B", [mem["B"] EXCEPT !.offer = clock', !.out = Offer(clock')])
  /\ count' = [count EXCEPT !.redoB = @ + 1]
  /\ UNCHANGED <<queue, unsent, net, asked, installs, shown>>

\* A answers the same offer again, with a new session.
RedoA ==
  LET a == mem["A"]
      g == count.gid + 1
  IN
  /\ RepairsLeft
  /\ a.out.type = "welcome"
  /\ Save("A", [a EXCEPT !.next = NewSession(g, a.next.peer),
                         !.out = IF Bug = "old answer kept" THEN @
                                 ELSE Welcome(g, a.answered)])
  /\ count' = [count EXCEPT !.gid = g, !.redoA = @ + 1]
  /\ UNCHANGED <<queue, unsent, net, asked, installs, shown, clock>>

Encrypt(p, c) ==
  /\ Save(p, [mem[p] EXCEPT !.cur = Sent(@)])
  /\ Later(p, App(p, mem[p].cur, c))

\* Chat always goes through the queue. How long it stays there is open: IRC may be
\* disconnected, or lines may be waiting for the sending speed.
EnterChat(p) ==
  LET c == count.chat + 1 IN
  /\ count.chat < MaxChats
  /\ count' = [count EXCEPT !.chat = c]
  /\ \/ /\ mem[p].cur # NoSession \/ mem[p].starting
        /\ Len(queue[p]) < MaxQueue \/ Bug = "no queue limit"
        /\ queue' = [queue EXCEPT ![p] = Append(@, c)]
        /\ UNCHANGED <<mem, saved, unsent, net>>
     \/ /\ Bug = "plaintext" /\ ~Paused(p) /\ mem[p].cur = NoSession
        /\ net' = net \cup {Plain(p, c)}
        /\ UNCHANGED <<mem, saved, queue, unsent>>
  /\ UNCHANGED <<asked, installs, shown, clock>>

SendQueued(p) ==
  /\ ~Paused(p) /\ mem[p].cur # NoSession /\ queue[p] # <<>>
  /\ Encrypt(p, Head(queue[p]))
  /\ queue' = [queue EXCEPT ![p] = Tail(@)]
  /\ UNCHANGED <<net, asked, installs, shown, clock, count>>

\* B asks for new keys, by schedule or by command.
Propose ==
  LET b == mem["B"]
      n == count.update + 1
  IN
  /\ count.rekey < MaxRekeys
  /\ b.cur # NoSession /\ ~Paused("B")
  /\ Save("B", [b EXCEPT !.out = Update(b.cur, n)])
  /\ count' = [count EXCEPT !.rekey = @ + 1, !.update = n]
  /\ UNCHANGED <<queue, unsent, net, asked, installs, shown, clock>>

\* p's state after it created a commit that applies B's update ref, or none.
Committed(p, ref) ==
  LET s == mem[p]
      n == count.commit + 1
  IN [s EXCEPT !.cur = NextEpoch(@, n), !.out = Commit(p, s.cur, n, ref)]

\* A replaces its own keys.
Rekey(p) ==
  /\ p = "A" \/ Bug = "B commits"
  /\ count.rekey < MaxRekeys
  /\ mem[p].cur # NoSession /\ ~mem[p].starting
  /\ mem[p].out = NoMsg \/ Bug = "early commit"
  /\ Save(p, Committed(p, 0))
  /\ count' = [count EXCEPT !.rekey = @ + 1, !.commit = @ + 1]
  /\ UNCHANGED <<queue, unsent, net, asked, installs, shown, clock>>

-----------------------------------------------------------------------------
\* Sending. A control message is sent from the saved state, any number of times.

SendControl(p) ==
  /\ mem[p].out # NoMsg
  /\ net' = net \cup {mem[p].out}
  /\ UNCHANGED <<mem, saved, queue, unsent, asked, installs, shown, clock, count>>

SendUnsent(p) ==
  \E m \in unsent[p] :
    /\ net' = net \cup {m}
    /\ unsent' = [unsent EXCEPT ![p] = @ \ {m}]
    /\ UNCHANGED <<mem, saved, queue, asked, installs, shown, clock, count>>

-----------------------------------------------------------------------------
\* Failures.

\* p's helper stops and starts again from what it saved. count.cut remembers the
\* last commit that was saved but not sent at that moment.
Crash(p) ==
  /\ count.crash < MaxCrashes
  /\ mem' = [mem EXCEPT ![p] = saved[p]]
  /\ queue' = [queue EXCEPT ![p] = <<>>]
  /\ unsent' = [unsent EXCEPT ![p] = {}]
  /\ count' = [count EXCEPT !.crash = @ + 1,
                            !.cut = IF /\ saved[p].out.type = "commit"
                                       /\ saved[p].out \notin net
                                    THEN saved[p].out.n ELSE @]
  /\ UNCHANGED <<saved, net, asked, installs, shown, clock>>

\* p loses its session state, but not its identity, its pin or its clock.
Lose(p) ==
  /\ count.lossA + count.lossB < MaxLosses
  /\ mem[p] # Fresh
  /\ mem' = [mem EXCEPT ![p] = Fresh]
  /\ saved' = [saved EXCEPT ![p] = Fresh]
  /\ queue' = [queue EXCEPT ![p] = <<>>]
  /\ unsent' = [unsent EXCEPT ![p] = {}]
  /\ count' = IF p = "A" THEN [count EXCEPT !.lossA = @ + 1]
                          ELSE [count EXCEPT !.lossB = @ + 1]
  /\ UNCHANGED <<net, asked, installs, shown, clock>>

\* p's waiting offer or Welcome is too old. It may expire at any time, because the
\* model does not know dates. count.back remembers the update or commit that p took up
\* again, if it had never been sent. If no session is left, nothing would ever send the
\* queued chat, so it is refused.
Expire(p) ==
  /\ RepairsLeft
  /\ mem[p].out.type \in {"offer", "welcome"}
  /\ Save(p, [mem[p] EXCEPT !.starting = FALSE, !.again = (p = "A"), !.offer = 0, !.next = NoSession,
                            !.out = mem[p].held, !.held = NoMsg])
  /\ count' = [count EXCEPT !.expire = @ + 1,
                            !.back = IF mem[p].held \in net THEN @
                                     ELSE mem[p].held]
  /\ queue' = IF mem[p].cur = NoSession /\ Bug # "queue kept"
              THEN [queue EXCEPT ![p] = <<>>] ELSE queue
  /\ UNCHANGED <<unsent, net, asked, installs, shown, clock>>

SaveLate(p) ==
  /\ Bug = "send first"
  /\ saved' = [saved EXCEPT ![p] = mem[p]]
  /\ UNCHANGED <<mem, queue, unsent, net, asked, installs, shown, clock, count>>

-----------------------------------------------------------------------------
\* Receiving. A message that no action accepts is dropped without any change.

\* A answers an offer that is newer than any it has answered, or the newest one again
\* if the answer to it expired.
ReceiveOffer(m) ==
  LET a == mem["A"]
      g == count.gid + 1
  IN
  /\ m.type = "offer" /\ Authentic("A", m)
  /\ a.starting \/ Bug = "no consent"
  /\ \/ m.n > a.answered
     \/ a.again /\ m.n = a.answered /\ Bug # "no second answer"
     \/ Bug = "any offer wins" /\ m.n # a.out.ref /\ g <= MaxStarts + 2
  /\ Save("A", [a EXCEPT !.answered = m.n, !.again = FALSE, !.next = NewSession(g, m.by),
                         !.out = Welcome(g, m.n)])
  /\ count' = [count EXCEPT !.gid = g]
  /\ UNCHANGED <<queue, unsent, net, asked, installs, shown, clock>>

ReceiveWelcome(m) ==
  LET b == mem["B"]
      s == NewSession(m.gid, m.by)
  IN
  /\ m.type = "welcome" /\ Authentic("B", m)
  /\ b.offer # 0 /\ m.ref = b.offer
  /\ Save("B", [b EXCEPT !.starting = FALSE, !.offer = 0, !.cur = Sent(s),
                         !.out = NoMsg, !.held = NoMsg, !.last = m])
  /\ Later("B", Ack(s))
  /\ installs' = [installs EXCEPT !["B"] = @ + 1]
  /\ UNCHANGED <<queue, net, asked, shown, clock, count>>

ReceiveUpdate(m) ==
  LET a == mem["A"] IN
  /\ m.type = "update" /\ Authentic("A", m)
  /\ ~a.starting
  /\ a.cur # NoSession /\ m.gid = a.cur.gid /\ m.hist = a.cur.hist
  /\ Save("A", Committed("A", m.n))
  /\ count' = [count EXCEPT !.commit = @ + 1]
  /\ UNCHANGED <<queue, unsent, net, asked, installs, shown, clock>>

\* If the commit does not contain B's waiting update, B makes a new one.
ReceiveCommit(m) ==
  LET b == mem["B"]
      s == NextEpoch(b.cur, m.n)
      waiting == b.out.type = "update"
      again == waiting /\ m.ref = 0
      n == count.update + 1
  IN
  /\ m.type = "commit" /\ Authentic("B", m)
  /\ ~b.starting
  /\ b.cur # NoSession /\ m.gid = b.cur.gid /\ m.hist = b.cur.hist
  /\ m.ref = 0 \/ (waiting /\ m.ref = b.out.n)
  /\ Save("B", [b EXCEPT !.cur = Sent(s), !.last = m,
                         !.out = IF again THEN Update(s, n) ELSE NoMsg])
  /\ Later("B", Ack(s))
  /\ count' = IF again THEN [count EXCEPT !.update = n] ELSE count
  /\ UNCHANGED <<queue, net, asked, installs, shown, clock>>

\* B sends the same acknowledgement again, because the first may have been lost. A
\* new one would let anyone who replays m use up B's message counters.
\* count.reacked remembers that this happened while A was still waiting.
ReceiveRepeated(m) ==
  LET b == mem["B"] IN
  /\ m # NoMsg /\ m = b.last /\ ~b.starting
  /\ Bug # "no repeated ack"
  /\ Later("B", Ack(b.cur))
  /\ count' = IF Ack(b.cur) \in net /\ mem["A"].out = m
              THEN [count EXCEPT !.reacked = 1] ELSE count
  /\ UNCHANGED <<mem, saved, queue, net, asked, installs, shown, clock>>

\* Chat or an acknowledgement, in the current or the previous epoch. The first one
\* in a session or epoch that A created confirms A's control message.
ReceiveApp(p, m) ==
  LET s == mem[p]
      confirms == s.next # NoSession /\ m.gid = s.next.gid
      c == IF confirms THEN s.next ELSE s.cur
      now == m.hist = c.hist
      past == Len(c.hist) > 0 /\ m.hist = PastHist(c)
      c2 == IF now THEN [c EXCEPT !.rcvd = @ \cup {m.n}]
                   ELSE [c EXCEPT !.rcvdPast = @ \cup {m.n}]
      done == \/ confirms
              \/ (now \/ Bug = "old chat confirms") /\ s.out.type = "commit"
  IN
  /\ m.type = "app"
  /\ c # NoSession /\ m.gid = c.gid /\ (now \/ past)
  /\ m.n \notin (IF now THEN c.rcvd ELSE c.rcvdPast) \/ Bug = "no replay check"
  /\ \/ /\ Authentic(p, m)
        /\ Save(p, [s EXCEPT !.cur = c2,
                             !.next = IF confirms THEN NoSession ELSE @,
                             !.starting = @ /\ ~confirms,
                             !.out = IF done THEN NoMsg ELSE @,
                             !.held = IF confirms \/ now THEN NoMsg ELSE @])
        /\ installs' = IF confirms THEN [installs EXCEPT ![p] = @ + 1] ELSE installs
        /\ shown' = IF m.chat = 0 THEN shown
                    ELSE [shown EXCEPT ![p][m.chat] = IF @ = 2 THEN 2 ELSE @ + 1]
     \/ /\ Bug = "late authentication" /\ ~Authentic(p, m) /\ ~confirms
        /\ Save(p, [s EXCEPT !.cur = c2])
        /\ UNCHANGED <<installs, shown>>
  /\ UNCHANGED <<queue, unsent, net, asked, clock, count>>

Receive ==
  \/ \E m \in net \cup Forged("A") : ReceiveOffer(m) \/ ReceiveUpdate(m)
  \/ \E m \in net \cup Forged("B") : \/ ReceiveWelcome(m)
                                     \/ ReceiveCommit(m)
                                     \/ ReceiveRepeated(m)
  \/ \E p \in Peers : \E m \in net \cup Forged(p) : ReceiveApp(p, m)

-----------------------------------------------------------------------------

Next ==
  \/ StartA \/ StartB \/ RedoA \/ RedoB \/ Propose \/ Receive
  \/ \E p \in Peers : \/ EnterChat(p) \/ SendQueued(p) \/ Rekey(p)
                      \/ SendControl(p) \/ SendUnsent(p)
                      \/ Crash(p) \/ Lose(p) \/ Expire(p) \/ SaveLate(p)

Spec == Init /\ [][Next]_vars

-----------------------------------------------------------------------------
\* Safety.

Sessions(p) == {mem[p].cur, mem[p].next} \ {NoSession}

SessionOK(s) ==
  /\ DOMAIN s = DOMAIN NoSession
  /\ s.gid \in Nat /\ s.peer \in {"none", "A", "B", Attacker}
  /\ s.hist \in Seq(1..count.commit) /\ s.sent \in Nat
  /\ s.rcvd \subseteq Nat /\ s.rcvdPast \subseteq Nat

TypeOK ==
  /\ \A p \in Peers :
       /\ DOMAIN mem[p] = DOMAIN Fresh
       /\ SessionOK(mem[p].cur) /\ SessionOK(mem[p].next)
       /\ mem[p].starting \in BOOLEAN
       /\ mem[p].offer \in 0..clock /\ mem[p].answered \in Nat
       /\ mem[p].out.type \in {"none", "offer", "welcome", "update", "commit"}
       /\ mem[p].last.type \in {"none", "welcome", "commit"}
       /\ mem[p].held.type \in {"none", "update", "commit"}
       /\ mem[p].again \in BOOLEAN
       /\ queue[p] \in Seq(1..MaxChats)
       /\ \A m \in unsent[p] : m.type = "app" /\ m.by = p
  /\ mem["A"].offer = 0 /\ mem["B"].next = NoSession
  /\ saved = mem
  /\ \A m \in net : DOMAIN m = DOMAIN NoMsg /\ m.ok /\ m.by \in Peers

\* INV-1
NoPlaintextOnWire == \A m \in net : m.type # "plain"

\* INV-2: every session a side installs uses up a start command of its own user, and
\* A installs none that B's user did not start. B can install more than A's user
\* started: until B's confirmation arrives, A's start command stays open.
ConsentBeforeInstall ==
  /\ \A p \in Peers : installs[p] <= asked[p]
  /\ installs["A"] <= asked["B"]

\* INV-2
PinnedPeerOnly == \A p \in Peers : \A s \in Sessions(p) : s.peer = Other(p)

\* INV-3: p could rebuild m, or knows that it has moved past m, from what it saved.
Covered(p, m) ==
  LET s == saved[p].cur IN
  IF m.type = "app"
  THEN \/ m.gid < s.gid
       \/ /\ m.gid = s.gid
          /\ Len(m.hist) < Len(s.hist) \/ (m.hist = s.hist /\ m.n <= s.sent)
  ELSE m = saved[p].out

PersistBeforeSend ==
  [][\A m \in net' \ net : m.type = "plain" \/ Covered(m.by, m)]_net

\* INV-3: the key a message is encrypted with. Each epoch has one chain of keys for
\* chat and one for control messages, where a peer uses only the first key.
KeyOf(m) == <<m.by, m.gid, m.hist, m.type, IF m.type = "app" THEN m.n ELSE 0>>

NoKeyReuse ==
  \A m1, m2 \in {m \in net : m.type \in {"app", "update", "commit"}} :
    KeyOf(m1) = KeyOf(m2) => m1 = m2

\* INV-4: whatever a peer has recorded as received was really sent by the other.
AuthBeforeChange ==
  \A p \in Peers :
    /\ mem[p].last \in net \cup {NoMsg}
    /\ mem["A"].answered \in {0} \cup {m.n : m \in {x \in net : x.type = "offer"}}
    /\ \A s \in Sessions(p) :
         LET from(h) == {m.n : m \in {x \in net : /\ x.type = "app" /\ x.by = Other(p)
                                                  /\ x.gid = s.gid /\ x.hist = h}}
         IN /\ s.rcvd \subseteq from(s.hist)
            /\ s.rcvdPast # {} => s.rcvdPast \subseteq from(PastHist(s))

\* INV-5
AtMostOnce == \A p \in Peers : \A c \in 1..MaxChats : shown[p][c] <= 1

\* INV-5. The window of accepted counters is a Rust test.
BoundedBuffers == \A p \in Peers : Len(queue[p]) <= MaxQueue

\* Queued chat has a session to go to, or a start command that may bring one.
NoStrandedChat ==
  \A p \in Peers : queue[p] # <<>> => mem[p].cur # NoSession \/ mem[p].starting

\* The offer or Welcome that is sent again and again belongs to the start command that
\* is open, and is the one whose answer will be accepted.
ControlMatchesState ==
  LET a == mem["A"]
      b == mem["B"]
  IN
  /\ (a.out.type = "welcome") = (a.next # NoSession)
  /\ a.next # NoSession =>
       a.starting /\ ~a.again /\ a.out.gid = a.next.gid /\ a.out.ref = a.answered
  /\ (b.out.type = "offer") = (b.offer # 0)
  /\ b.starting = (b.offer # 0) /\ (b.offer # 0 => b.out.n = b.offer)
  /\ \A p \in Peers : mem[p].held # NoMsg => mem[p].starting

OnlyACommits == \A m \in net : m.type = "commit" => m.by = "A"

\* Pairs of sessions that A and B hold with the same ID.
Shared == {<<a, b>> \in Sessions("A") \X Sessions("B") : a.gid = b.gid}

SameEpochSameState ==
  \A pair \in Shared :
    Len(pair[1].hist) = Len(pair[2].hist) => pair[1].hist = pair[2].hist

EpochLead ==
  \A pair \in Shared : Len(pair[1].hist) - Len(pair[2].hist) \in {0, 1}

-----------------------------------------------------------------------------
\* Reachability. Each of these is false in some reachable state, and TLC must say so.

InSync ==
  /\ mem["A"].cur # NoSession
  /\ mem["A"].cur.gid = mem["B"].cur.gid /\ mem["A"].cur.hist = mem["B"].cur.hist
  /\ \A p \in Peers : ~Paused(p)

NeverActive == ~InSync

\* A commit that contains B's update has been confirmed.
NeverUpdated == ~(InSync /\ \E m \in net : m.type = "commit" /\ m.ref # 0)

\* A committed on its own while B's update was on its way; B's second update worked.
NeverCrossed ==
  ~(InSync /\ \E u, c, d \in net :
      /\ u.type = "update" /\ c.type = "commit" /\ d.type = "commit"
      /\ u.hist = c.hist /\ u.gid = c.gid /\ c.ref = 0
      /\ d.gid = c.gid /\ d.hist = Append(c.hist, c.n) /\ d.ref # 0)

\* Chat sent before an update is shown after it.
NeverLateChat ==
  ~\E p \in Peers : mem[p].cur.rcvdPast # {} /\ \E m \in net :
      /\ m.type = "app" /\ m.chat # 0 /\ m.by = Other(p) /\ m.gid = mem[p].cur.gid
      /\ m.hist = PastHist(mem[p].cur) /\ shown[p][m.chat] = 1

\* A queued chat m in one session, and B showed it in the next. A had sent e in the old
\* session before it queued m, because the queue holds one message. B sent d there after
\* that, and A never installs a session before B does.
NeverQueuedAcross ==
  ~\E e, m, d \in net :
      /\ e.type = "app" /\ m.type = "app" /\ d.type = "app"
      /\ e.by = "A" /\ m.by = "A" /\ d.by = "B"
      /\ 0 < e.chat /\ e.chat < m.chat /\ m.chat < d.chat
      /\ e.gid = d.gid /\ d.gid < m.gid /\ shown["B"][m.chat] = 1

\* A second session has replaced the first on both sides.
NeverReplaced == ~(InSync /\ installs["A"] = 2)

\* A crashed after saving a commit and before sending it, and B applied that commit.
NeverResumedCommit ==
  ~(InSync /\ \E i \in DOMAIN mem["B"].cur.hist : mem["B"].cur.hist[i] = count.cut)

\* A was still waiting when B acknowledged the same commit again.
NeverReacked ==
  ~(InSync /\ count.reacked = 1 /\ mem["B"].last.type = "commit")

\* Both sides replaced the session after one of them lost its state.
NeverReplacedAfterLossA == ~(InSync /\ count.lossA = 1 /\ installs["A"] = 2)
NeverReplacedAfterLossB == ~(InSync /\ count.lossB = 1 /\ installs["B"] = 2)

\* A answered the same offer twice, so the second time it was a replay, and then
\* replaced that answer by one to a newer offer.
NeverReplayedOffer ==
  ~(InSync /\ \E v, w \in net :
      /\ v.type = "welcome" /\ w.type = "welcome" /\ v.ref = w.ref /\ v.gid < w.gid
      /\ mem["A"].cur.gid > w.gid)

\* Both sides installed their first session from the newest offer, after an earlier offer
\* or Welcome had expired.
NeverAfterExpiry ==
  ~(/\ InSync /\ count.expire = 1 /\ \A p \in Peers : installs[p] = 1
    /\ mem["B"].last.type = "welcome" /\ mem["B"].last.ref = clock)

\* A's second answer to the same offer became the session.
NeverAfterRedoA ==
  ~(InSync /\ count.redoA = 1 /\ \E v, w \in net :
      /\ v.type = "welcome" /\ w.type = "welcome" /\ v.ref = w.ref /\ v.gid < w.gid
      /\ mem["A"].cur.gid = w.gid)

\* The offer that replaced B's first one became the session.
NeverAfterRedoB ==
  ~(/\ InSync /\ count.redoB = 1 /\ asked["B"] = 1
    /\ mem["B"].last.type = "welcome" /\ mem["B"].last.ref = 2)

\* B's update was set aside by a start command that expired, and then succeeded.
NeverUpdatedAfterExpiry ==
  ~(InSync /\ count.back.type = "update" /\ \E c \in net :
      /\ c.type = "commit" /\ c.ref = count.back.n
      /\ \E i \in DOMAIN mem["B"].cur.hist : mem["B"].cur.hist[i] = c.n)

\* The same for a commit of A, which A had applied but not sent when its user ran start.
NeverCommittedAfterExpiry ==
  ~(InSync /\ count.back.type = "commit" /\ \E i \in DOMAIN mem["B"].cur.hist :
      mem["B"].cur.hist[i] = count.back.n)
====
