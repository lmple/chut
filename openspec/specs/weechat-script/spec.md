# weechat-script Specification

## Purpose

Defines the WeeChat script: what the user sees and can do, which lines pass between IRC and the
helper, and what must never reach IRC or the disk.

## Requirements

### Requirement: WEE-1 One peer
The script SHALL serve one peer, set by the user as a server and a nick, and saved. Only private messages from that nick on that server SHALL reach the helper. Without a peer the script MUST NOT start the helper or send anything. Nicks are compared as IRC servers do, without regard to case. Supports INV-1.

#### Scenario: Someone else sends a frame
- **WHEN** another nick, or the same nick on another server, sends a line that looks like a frame
- **THEN** the helper does not receive it, and WeeChat shows it like any other message

#### Scenario: No peer set
- **WHEN** the script is loaded for the first time
- **THEN** no helper runs, and the status names the command that sets the peer

### Requirement: WEE-2 Following a nick change
When the script sees the peer change nick, it SHALL use the new nick, and say so, unless the name cannot be a nick. It SHALL return to the saved nick when the followed nick is gone or the saved nick comes online. The saved nick MUST stay unchanged. After 100 changes since it was loaded, the script MUST stop following and say so. Supports INV-1, INV-5.

#### Scenario: Peer changes nick
- **WHEN** the peer changes nick in a shared channel
- **THEN** frames go to the new nick, frames from it reach the helper, and the user is told

#### Scenario: Peer comes back
- **WHEN** the followed nick quits and the saved nick comes online
- **THEN** the script uses the saved nick again

### Requirement: WEE-3 Helper runs with the script
The script SHALL start the helper when it is loaded and a peer is set, and SHALL stop it cleanly when it is unloaded, when WeeChat quits and before an upgrade. If the helper or the identity is missing, the script MUST say what the user can do. The number of waiting messages MUST be visible at all times, because they are lost when the helper stops. Supports INV-3.

#### Scenario: Normal end
- **WHEN** WeeChat quits, upgrades, or unloads the script
- **THEN** no helper is left running, and the next start does not report `unclean_stop`

#### Scenario: No identity
- **WHEN** the helper reports `no_identity`
- **THEN** the script tells the user to run `chut init` in a terminal

### Requirement: WEE-4 Unexpected end of the helper
If the helper ends without being asked to, the script SHALL say so, mark every message that is neither sent nor refused as possibly not sent, and refuse new messages. It MUST NOT start the helper again until the user asks for it. The guard MUST stay on. Supports INV-1, INV-2.

#### Scenario: Helper killed while messages wait
- **WHEN** the helper is killed while two messages wait
- **THEN** both are marked as possibly not sent, neither is sent later, and the helper stays off until `/chut restart`

#### Scenario: Helper does not read
- **WHEN** the helper stops reading its input
- **THEN** WeeChat stays responsive, and once the limit of buffered commands is reached the helper is treated as ended

### Requirement: WEE-5 Only frames are sent
The script SHALL send to IRC only the text of `send_line` events, unchanged, to the peer on the chosen server. It MUST check that the text is a single line that starts like a frame, and otherwise send nothing and report it. Supports INV-1.

#### Scenario: Other events
- **WHEN** the helper emits `chat`, `error` or an event that the script does not know
- **THEN** nothing is sent to IRC

#### Scenario: Damaged line
- **WHEN** a `send_line` text contains a line break or is not a frame
- **THEN** nothing is sent, and the script reports an error without the text

### Requirement: WEE-6 Frames are not shown
Frames from the peer, and copies of its own frames that the server sends back, SHALL be neither shown nor logged by WeeChat. Frames from the peer SHALL be passed to the helper in the order in which they arrive. If no helper runs, the script MUST report that encrypted messages are being lost, at most once per minute. Supports INV-5, INV-6.

#### Scenario: Server echoes messages
- **WHEN** the server sends the user's own frames back
- **THEN** they are not shown and do not reach the helper

#### Scenario: Peer writes without encryption
- **WHEN** the peer sends an ordinary message
- **THEN** it appears in the normal query and never in the chut buffer

#### Scenario: Helper not running
- **WHEN** 100 frames arrive within a minute while no helper runs
- **THEN** none is shown, and the user sees one report

### Requirement: WEE-7 Waiting for the peer
The script SHALL tell the helper that IRC is connected only while the server is connected and the peer is not known to be offline. Messages entered meanwhile wait, and the script SHALL name the reason. An unknown presence counts as online, and so does any frame from the peer. If the server says that there is no such nick, the script SHALL report that the last lines were lost.

#### Scenario: Peer offline
- **WHEN** WeeChat reports that the peer has left, and the user enters a message
- **THEN** no line is sent, the message is shown as waiting because the peer is offline, and it is sent when the peer is back

#### Scenario: Server without news
- **WHEN** WeeChat has not learned yet whether the peer is online
- **THEN** messages are sent

#### Scenario: Peer heard before the news
- **WHEN** a frame from the peer arrives while WeeChat still reports them as offline
- **THEN** messages are sent again

### Requirement: WEE-8 Chat stays off the disk
Chat, sent or received, SHALL NOT be written to any file by the script or, through it, by WeeChat: not to logs, the input history, or the file of an upgrade. There MUST be no setting that changes this. The script MUST close its buffer before an upgrade. Not covered is a dump by WeeChat, after a crash or with `/debug dump`: it contains the last 100 lines of the buffer, the text in the input line and its undo history. Supports INV-6.

#### Scenario: Logging everything
- **WHEN** the user sets the highest log level and chats
- **THEN** no file of WeeChat contains the chat

#### Scenario: Upgrade
- **WHEN** the user runs `/upgrade` after sending and receiving chat, with text left in the input line
- **THEN** the file of the upgrade contains none of it

### Requirement: WEE-9 Text cannot pretend
All text from outside the script SHALL be made safe before it is shown. Line breaks are kept, but each further line MUST carry a mark that text cannot produce. A tab becomes spaces. Every other control character, and every character that changes the direction of text, MUST be shown as its code, for example `<U+001B>`. Nothing may be dropped silently. Supports INV-5.

#### Scenario: Forged line
- **WHEN** the peer sends a line break, the user's nick, a tab and some text
- **THEN** it is shown as a further line of the peer's message

#### Scenario: Zero byte
- **WHEN** a message contains a zero byte or codes that WeeChat itself uses for colours
- **THEN** the message is shown with these characters as codes, and no colour changes because of them

#### Scenario: Letters of any script
- **WHEN** a message contains accents, emoji or Hebrew letters
- **THEN** they are shown unchanged

### Requirement: WEE-10 Formatting
In chat text, the script SHALL show the IRC codes for bold, italic, underline, strikethrough, reverse, colours and reset as formatting. It MUST NOT do so in nicks, reasons, errors or status lines. Formatting MUST end with its line. Text of the user is sent exactly as entered, and shown as the peer will see it.

#### Scenario: Colour from the peer
- **WHEN** the peer sends a word in red and bold
- **THEN** it is shown in red and bold, and the next line is not

#### Scenario: Colour entered by the user
- **WHEN** the user enters bold text with WeeChat's own keys
- **THEN** the peer receives the same codes, and both see it in bold

### Requirement: WEE-11 State of a message
Each message of the user SHALL be shown once, at once, with a short mark that changes in place: waiting, not sent, possibly not sent, or none once all of it was handed to IRC. It MUST NOT be called delivered. The reason for waiting SHALL stand in the title, and the reason for not sending in a line after the message. Marks, also those on the peer's messages, MUST stand where message text cannot. The script MUST NOT send a message again by itself. Supports INV-1.

#### Scenario: Waiting and then sent
- **WHEN** a message first waits and is then handed over
- **THEN** the title says why it waits, and the same line then loses its mark

#### Scenario: Refused
- **WHEN** a message is longer than 4096 bytes
- **THEN** it is marked as not sent, and the next line says why

#### Scenario: Late and missing messages
- **WHEN** the helper reports a gap of 2, and later one of the two arrives
- **THEN** the user sees that 2 messages are missing, and then the message, marked as late

### Requirement: WEE-12 Entering chat
Text entered in the chut buffer SHALL go to the helper only. `/me ` at the start sends an action, which both sides show as one. Any other text that starts with `/` is a command of WeeChat and MUST NOT be sent as chat; `//` sends text that starts with `/`. Earlier messages SHALL be available with the arrow keys, from memory only. Supports INV-1, INV-6.

#### Scenario: Action
- **WHEN** the user enters `/me waves`
- **THEN** both sides show it as an action of the user, and nothing is sent unencrypted

#### Scenario: Mistyped command
- **WHEN** the user enters `/strat`
- **THEN** nothing is sent

#### Scenario: Arrow key
- **WHEN** a message was refused and the user presses the up arrow
- **THEN** its text is in the input line again

### Requirement: WEE-13 Trust only by command
The script SHALL pin, start and replace keys only when the user enters the command. If a peer is already pinned, `pin` MUST be refused without `-replace`, saying that another fingerprint deletes the session. When an offer arrives, the script SHALL show its fingerprint, its age and the command that accepts it. Supports INV-2.

#### Scenario: Second pin
- **WHEN** a peer is pinned and the user enters `/chut pin` with a fingerprint
- **THEN** nothing is pinned, the session is kept, and the user is told about `-replace`

#### Scenario: Offer held back
- **WHEN** an offer arrives that was made 3 days ago
- **THEN** the user sees that it is 3 days old, and no session starts until they enter `/chut start`

### Requirement: WEE-14 Status
`/chut` SHALL show the user's own fingerprint, the peer and the nick in use, whether a peer is pinned, whether the helper runs, the state of the session, the number of waiting messages, and whether the guard is on. New states, completed updates and errors MUST be reported in the chut buffer. Supports INV-2.

#### Scenario: Keys replaced
- **WHEN** the peer's update of the keys is complete
- **THEN** the user sees that the keys were replaced, and the epoch

### Requirement: WEE-15 Guard
While the script is loaded and a peer is set, the script SHALL stop every private message and notice to the peer on the chosen server that is not a frame it is sending itself. This includes actions, automatic replies and raw commands. It covers the saved nick and every nick that was followed. Channels and other nicks MUST NOT be affected. Supports INV-1.

#### Scenario: Ways around the query
- **WHEN** the user sends to the peer with `/msg`, `/me`, `/notice`, `/ctcp`, `/dcc`, or `/quote` with tags, another case, or a list of targets
- **THEN** the server receives none of it

#### Scenario: Server renames the peer
- **WHEN** the server claims that the peer has a new nick, and the user writes to the old one
- **THEN** nothing is sent

#### Scenario: Shared channel
- **WHEN** the user writes in a channel that the peer is in
- **THEN** the message is sent as usual

### Requirement: WEE-16 Stopped text is not shown as sent
Text and commands that the guard stops SHALL be stopped before WeeChat shows or logs them, with a hint naming the chut buffer and `/chut guard off`. Text typed in the query MUST stay in the input line. A second check MUST stand directly before the server. If that check fails for any reason, it MUST stop the line. Supports INV-1, INV-6.

#### Scenario: Typed in the query
- **WHEN** the user enters text in the normal query with the peer
- **THEN** nothing is sent, shown as sent or logged, a hint appears, and the text is still in the input line

#### Scenario: Error in the check
- **WHEN** the check before the server fails with an error
- **THEN** the line is not sent, and the error is reported without the text

### Requirement: WEE-17 Guard off on purpose
The user SHALL be able to turn the guard off and on. It MUST be on again after the script is loaded again, and MUST NOT be saved as off. While it is off, the status and the chut buffer's title MUST show it. Frames and chat in the chut buffer are not affected by it. Supports INV-1.

#### Scenario: Forgotten
- **WHEN** the user turns the guard off and starts WeeChat again
- **THEN** the guard is on

### Requirement: WEE-18 Errors reveal nothing
If anything in the script fails, it SHALL report where and which kind of error, without chat, frames or other content. A failure MUST NOT cause anything to be sent or shown as sent. A single failure MUST NOT stop later messages from being handled. Supports INV-1, INV-6.

#### Scenario: Failure while showing a message
- **WHEN** showing a received message fails
- **THEN** the report contains none of its text, and the next message is shown

### Requirement: WEE-19 Limits
Nothing that IRC or the helper sends SHALL make the script use memory without a limit or stop WeeChat from responding. Lines of the helper longer than 65536 bytes and lines that are not valid JSON MUST be reported and treated as an unexpected end of the helper. Supports INV-5.

#### Scenario: Output without line breaks
- **WHEN** the helper writes 1 MiB without a line break
- **THEN** the script stops it, reports it and keeps at most the limit in memory

#### Scenario: Split output
- **WHEN** an event arrives in several pieces, cut inside a character
- **THEN** it is handled once and correctly
