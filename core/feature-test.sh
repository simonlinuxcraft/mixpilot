#!/bin/sh
# Live checks for the sound and microphone features. Audio only goes to temporary null sinks and a
# virtual test microphone; the real microphone and speakers are never used.
cd "$(dirname "$0")" || exit 1
# Never against the user's real audio: only inside ./sandbox.sh
case "$PIPEWIRE_RUNTIME_DIR" in *mixpilot-sandbox*) ;; *) echo "run me through ./sandbox.sh"; exit 1 ;; esac
export LC_ALL=C
W=${TMPDIR:-/tmp}/mixpilot-feat
mkdir -p "$W/cfg/mixpilot"
BIN=./target/release/mixpilot-core
STATE=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/mixpilot/state.json
FAILS=0
D= FEED= MEDIA= MUSIC= CHAT= MODS= VIEW=

cleanup() {
  for p in $FEED $MEDIA $MUSIC $CHAT $VIEW $D; do kill "$p" 2>/dev/null; done
  wait 2>/dev/null
  for m in $MODS; do pactl unload-module "$m" 2>/dev/null; done
  FEED= MEDIA= MUSIC= CHAT= D= MODS= VIEW=
}
trap cleanup EXIT
trap 'exit 130' INT TERM
check() { if [ "$2" = ok ]; then echo "  ok    $1"; else echo "  FAIL  $1 ($2)"; FAILS=$((FAILS + 1)); fi; }
module() { m=$(pactl load-module "$@") && MODS="$m $MODS"; }
links_of() { pw-link -l | awk -v n="$1:" 'index($0, n) == 1 {cur = 1; next} /^[^ ]/ {cur = 0} cur && /\|->/ {sub(/.*\|-> /, ""); sub(/:.*/, ""); print}' | sort -u | tr '\n' ' '; }
alive() { kill -0 "$D" 2>/dev/null && echo ok || echo "daemon died: $(tail -2 "$W/daemon.log")"; }

# patch the config: each argument is a JSON object deep-merged into it
cfg() {
  python3 - "$W/cfg/mixpilot/config.json" "$@" <<'EOF'
import json, os, sys
path = sys.argv[1]
c = json.load(open(path)) if os.path.exists(path) else {}
def merge(a, b):
    for k, v in b.items():
        if isinstance(v, dict) and isinstance(a.get(k), dict): merge(a[k], v)
        else: a[k] = v
for p in sys.argv[2:]: merge(c, json.loads(p))
open(path + '.tmp', 'w').write(json.dumps(c)); os.rename(path + '.tmp', path)
EOF
  sleep 0.4
}

# RMS of a 1 s recording; $1 = node, $2 = extra pw-record args
rms() {
  : >"$W/cap.wav"
  timeout 1.5 pw-record $2 --target "$1" --rate 48000 --channels 1 --format s16 "$W/cap.wav" >/dev/null 2>&1
  python3 -c "
import wave,array,math
try:
    w=wave.open('$W/cap.wav'); a=array.array('h',w.readframes(w.getnframes())); a=a[len(a)//3:]
    print('%.4f'%(math.sqrt(sum(x*x for x in a)/len(a))/32768) if a else 'nan')
except Exception: print('nan')"
}
near() { python3 -c "import sys; a,b=float('$1'),float('$2'); sys.exit(0 if abs(a-b)<=max(0.01,b*0.15) else 1)" 2>/dev/null && echo ok || echo "got $1, want $2"; }
less() { python3 -c "import sys; sys.exit(0 if float('$1') < float('$2') else 1)" 2>/dev/null && echo ok || echo "got $1, want below $2"; }

# max of a level over 1 s of state snapshots; $1 = python expression on the state dict s
level() {
  python3 -c "
import json,time
m=0.0
for _ in range(20):
    try: s=json.load(open('$STATE')); m=max(m, float($1))
    except Exception: pass
    time.sleep(0.05)
print('%.4f'%m)"
}

# "rms peak" of a 1.5 s recording from the virtual microphone
stats() {
  : >"$W/cap.wav"
  timeout 2 pw-record --target mixpilot_mic --rate 48000 --channels 1 --format s16 "$W/cap.wav" >/dev/null 2>&1
  python3 -c "
import wave,array,math
w=wave.open('$W/cap.wav'); a=array.array('h',w.readframes(w.getnframes()))[24000:]
print('%.4f %.4f'%(math.sqrt(sum(x*x for x in a)/max(1,len(a)))/32768, max(map(abs,a or [0]))/32768))"
}
nid() { pw-cli ls Node | awk -v n="$1" '/^\tid /{id=$2} $0 ~ "node.name = \""n"\"" {sub(",","",id); print id}'; }
between() { python3 -c "import sys; sys.exit(0 if $2 <= float('$1') <= $3 else 1)" 2>/dev/null && echo ok || echo "got $1, want $2..$3"; }
feed() {
  [ -n "$FEED" ] && kill "$FEED" 2>/dev/null
  pw-cat -p --target mp_test_micbus -P '{ node.name=feed_mic }' "$W/$1" >/dev/null 2>&1 &
  FEED=$!
  sleep 0.5
}
gaps() {
  python3 -c "
import wave,array
w=wave.open('$1'); a=array.array('h',w.readframes(w.getnframes()))[12000:]
g=r=0
for x in a:
    if abs(x)<40:
        r+=1
        if r==4: g+=1
    else: r=0
print(g)"
}

python3 -c "
import wave,math,struct,random
def save(name, gen, secs=60, right=1):
    w=wave.open('$W/'+name,'w'); w.setnchannels(2); w.setsampwidth(2); w.setframerate(48000)
    w.writeframes(b''.join(struct.pack('<hh',v,v*right) for v in (gen(i) for i in range(48000*secs))))
save('tone.wav', lambda i: int(16384*math.sin(2*math.pi*440*i/48000)))
save('quiet.wav', lambda i: int(32768*0.03*math.sin(2*math.pi*440*i/48000)), 20)
save('loud.wav', lambda i: int(32767*0.9*math.sin(2*math.pi*440*i/48000)), 20)
save('left.wav', lambda i: int(32767*0.9*math.sin(2*math.pi*440*i/48000)), 20, 0)
save('fan.wav', lambda i: int(random.gauss(0, 180)), 20)
random.seed(1)
save('noise.wav', lambda i: int(random.gauss(0, 3000)), 20)"

module module-null-sink sink_name=mp_test_out
module module-null-sink sink_name=mp_test_micbus
module module-remap-source source_name=mp_test_mic master=mp_test_micbus.monitor
printf "{}" >"$W/cfg/mixpilot/config.json"
cfg '{"output":"mp_test_out","input":"mp_test_mic","ducking":true,
      "mic":{"mute":false,"noise":"off","agc":false,"gate":false,"voice":"natural","monitor":false},
      "rules":[{"match":"mp_test_chat","channel":"chat"},{"match":"mp_test_media","channel":"media"},{"match":"mp_test_music","channel":"music"}]}'
XDG_CONFIG_HOME="$W/cfg" $BIN >"$W/daemon.log" 2>&1 &
D=$!
sleep 1.5
# state writes in 3 s: once a second without a window, 20 Hz while one asks like the app does
writes() { python3 -c "
import os,time
seen=set(); end=time.time()+3
while time.time()<end:
    try: seen.add(os.stat('$STATE').st_mtime_ns)
    except OSError: pass
    time.sleep(0.005)
print(len(seen))"; }
n=$(writes)
check "state written about once a second without a window ($n in 3 s)" "$(between "$n" 2 5)"
(while :; do : >"${STATE%/*}/viewer"; sleep 1; done) &
VIEW=$!
sleep 0.2
n=$(writes)
check "state written at 20 Hz while a window watches ($n in 3 s)" "$(between "$n" 50 62)"

echo "-- microphone"
check "running" "$(alive)"
check "microphone closed while nobody listens" "$([ -z "$(pw-link -l | grep 'mixpilot_mic_in:')" ] && echo ok || echo 'mic is linked')"
feed tone.wav
v=$(rms mixpilot_mic)
check "processed voice arrives at Mixpilot Mikrofon" "$(near "$v" 0.354)"
check "raw microphone peak reported for the clip warning" "$(near "$(level "s['levels']['mic_raw']")" 0.5)"
feed left.wav
check "raw peak of a microphone on one stereo input" "$(near "$(level "s['levels']['mic_raw']")" 0.9)"
feed tone.wav
check "microphone opened for the listener" "$(grep -Fq 'mic_active' "$W/daemon.log" && echo ok || echo 'no activation logged')"
check "test source used, not the real microphone" "$(pw-link -l | grep -q 'mp_test_mic:capture' || grep -Fq 'input ["mp_test_mic"]' "$W/daemon.log" && echo ok || echo 'input target not applied')"
cfg '{"mic_devices":{"mp_test_mic":{"level":50,"agc":false,"gate":false,"noise":"off","voice":"natural","deess":"off"}}}'
rms mixpilot_mic >/dev/null
sysvol=$(pactl get-source-volume mp_test_mic | awk -F/ 'NR==1 {gsub(/[ %]/, "", $2); print $2}')
check "input level 50 % sets the system level of the source ($sysvol %)" "$([ "$sysvol" = 50 ] && echo ok || echo "got $sysvol")"
check "input level 50 % -> 0.044" "$(near "$(rms mixpilot_mic)" 0.0442)"
check "state file reports the system level" "$(python3 -c "import json; v=json.load(open('$STATE')).get('mic_level'); print('ok' if v == 50 else v)")"
cfg '{"mic_devices":{"mp_test_mic":{"level":100}},"mic":{"mute":true}}'
rms mixpilot_mic >/dev/null
python3 -c "import json; p='$W/cfg/mixpilot/config.json'; c=json.load(open(p)); c.pop('mic_devices'); json.dump(c, open(p, 'w'))"
sleep 0.4
check "mic muted -> silence" "$(near "$(rms mixpilot_mic)" 0)"
cfg '{"mic":{"mute":false}}'
# a new session must not glide from the last one: unmuted, closed, muted while nobody listened
rms mixpilot_mic >/dev/null
sleep 2.5
cfg '{"mic":{"mute":true}}'
: >"$W/cap.wav"
timeout 1.5 pw-record --target mixpilot_mic --rate 48000 --channels 1 --format s16 "$W/cap.wav" >/dev/null 2>&1
p=$(python3 -c "import wave,array; w=wave.open('$W/cap.wav'); a=array.array('h',w.readframes(w.getnframes())); print('%.4f'%(max(map(abs,a or [0]))/32768))")
check "muted while closed -> silent from the first sample (peak $p)" "$(near "$p" 0)"
cfg '{"mic":{"mute":false}}'
# back to "system default" after a pinned device, while the microphone is open
module module-remap-source source_name=mp_test_mic2 master=mp_test_micbus.monitor
pactl set-default-source mp_test_mic2
timeout 3 pw-record --target mixpilot_mic "$W/hold.wav" >/dev/null 2>&1 &
HOLD=$!
sleep 1
cfg '{"input":""}'
sleep 1
check "input back to the system default (pinned before)" "$(case "$(links_of mp_test_mic2)" in *mixpilot_mic_in*) echo ok ;; *) echo "still on: $(links_of mp_test_mic)" ;; esac)"
pactl set-default-source mp_test_mic
sleep 0.5
check "a new system default starts the microphone fresh" "$(grep -Fq 'microphone follows "mp_test_mic"' "$W/daemon.log" && echo ok || echo 'move not noticed')"
cfg '{"input":"mp_test_mic"}'
wait $HOLD
# PipeWire removes the capture under the core when the device goes away; the core has to stay up
timeout 3 pw-record --target mixpilot_mic "$W/hold.wav" >/dev/null 2>&1 &
HOLD=$!
sleep 1
pw-cli destroy "$(nid mixpilot_mic_in)" >/dev/null 2>&1
wait $HOLD
check "running after PipeWire removed the microphone stream" "$(alive)"
check "voice arrives again after that" "$(near "$(rms mixpilot_mic)" 0.354)"
kill $FEED; FEED=
pw-cat -p --target mp_test_micbus -P '{ node.name=feed_noise }' "$W/noise.wav" >/dev/null 2>&1 &
FEED=$!
sleep 0.5
off=$(rms mixpilot_mic)
cfg '{"mic":{"noise":"strong"}}'
sleep 1
strong=$(rms mixpilot_mic)
check "noise suppression removes white noise ($off -> $strong)" "$(less "$strong" "$(python3 -c "print($off*0.3)")")"
cfg '{"mic":{"noise":"off"}}'

echo "-- microphone quality"
cfg '{"mic":{"agc":true,"voice":"natural","gate":false}}'
feed quiet.wav
sleep 2
set -- $(stats)
check "auto level lifts a quiet voice to about -23 dBFS (rms $1)" "$(between "$1" 0.045 0.11)"
feed loud.wav
sleep 1.5
set -- $(stats)
check "auto level tames a loud voice (rms $1)" "$(between "$1" 0.045 0.11)"
check "no peak above -3 dBFS (peak $2)" "$(between "$2" 0 0.709)"
cfg '{"mic":{"voice":"broadcast"}}'
set -- $(stats)
check "a config that still says broadcast gets podcast (rms $1, peak $2)" "$( [ "$(between "$1" 0.045 0.11)" = ok ] && between "$2" 0 0.709 || between "$1" 0.045 0.11)"
cfg '{"mic":{"voice":"podcast"}}'
set -- $(stats)
check "podcast keeps the level (rms $1) below -3 dBFS (peak $2)" "$( [ "$(between "$1" 0.045 0.11)" = ok ] && between "$2" 0 0.709 || between "$1" 0.045 0.11)"
# broadband noise shows the presets best: radio cuts everything outside 300 Hz to 3.5 kHz
# (the de-esser would pull the noise down in both, so it is off to compare the filters alone)
cfg '{"mic":{"agc":false,"voice":"natural","noise":"off","deess":"off"}}'
feed noise.wav
natural=$(stats | cut -d' ' -f1)
cfg '{"mic":{"voice":"radio"}}'
radio=$(stats | cut -d' ' -f1)
check "radio preset is clearly different ($natural -> $radio)" "$(less "$radio" "$(python3 -c "print($natural*0.7)")")"
# realistic fan noise around -45 dBFS: the gate has to make the pauses silent
cfg '{"mic":{"voice":"natural","noise":"off","gate":false}}'
feed fan.wav
open_gate=$(stats | cut -d' ' -f1)
cfg '{"mic":{"gate":true}}'
sleep 1
closed_gate=$(stats | cut -d' ' -f1)
check "gate silences the pauses ($open_gate -> $closed_gate)" "$(less "$closed_gate" "$(python3 -c "print(max($open_gate*0.01, 0.00005))")")"
cfg '{"mic":{"gate":false,"noise":"off","monitor":true}}'
feed tone.wav
# 4096 needs a raised max-quantum, some setups run that way to save power
pw-metadata -n settings 0 clock.max-quantum 8192 >/dev/null
for q in 256 1024 4096 8192; do
  pw-metadata -n settings 0 clock.force-quantum $q >/dev/null
  sleep 1
  : >"$W/g.wav"
  timeout 4 pw-record --target mixpilot_mic --rate 48000 --channels 1 --format s16 "$W/g.wav" >/dev/null 2>&1
  check "no dropouts in Mixpilot Mikrofon at quantum $q" "$(n=$(gaps "$W/g.wav"); [ "$n" = 0 ] && echo ok || echo "$n dropouts")"
  : >"$W/m.wav"
  timeout 4 pw-record -P '{ stream.capture.sink=true }' --target mp_test_out --rate 48000 --channels 1 --format s16 "$W/m.wav" >/dev/null 2>&1
  check "no dropouts when monitoring at quantum $q" "$(n=$(gaps "$W/m.wav"); [ "$n" = 0 ] && echo ok || echo "$n dropouts")"
done
cfg '{"mic":{"monitor":false}}'
kill $FEED; FEED=
pw-cat -p --target mp_test_out -P '{ node.name=mp_test_media application.name=mp_test_media }' "$W/tone.wav" >/dev/null 2>&1 &
MEDIA=$!
for q in 256 1024 4096 8192; do
  pw-metadata -n settings 0 clock.force-quantum $q >/dev/null
  sleep 1
  : >"$W/c.wav"
  timeout 4 pw-record -P '{ stream.capture.sink=true }' --target mp_test_out --rate 48000 --channels 1 --format s16 "$W/c.wav" >/dev/null 2>&1
  check "no dropouts in a channel at quantum $q" "$(n=$(gaps "$W/c.wav"); [ "$n" = 0 ] && echo ok || echo "$n dropouts")"
done
kill $MEDIA; MEDIA=
pw-metadata -n settings 0 clock.force-quantum 0 >/dev/null
pw-metadata -n settings 0 clock.max-quantum 0 >/dev/null
sleep 3
check "microphone closes again after the listener left" "$(grep -Fq 'mic_paused' "$W/daemon.log" && echo ok || echo 'still open')"

echo "-- settings per microphone"
kill $FEED; FEED=
timeout 10 pw-record --target mixpilot_mic "$W/hold.wav" >/dev/null 2>&1 &
HOLD=$!
sleep 1
cfg '{"mic":{"agc":false,"voice":"natural","gate":false,"noise":"off"},"mic_devices":{"mp_test_mic":{"agc":true,"voice":"natural","gate":false,"noise":"off"}}}'
feed quiet.wav
sleep 2
set -- $(stats)
check "state names the microphone in use" "$(python3 -c "import json; d=json.load(open('$STATE')).get('mic_device'); print('ok' if d == 'mp_test_mic' else d)")"
check "its own settings apply: auto level on for this microphone only (rms $1)" "$(between "$1" 0.045 0.11)"
# the level set last time, changed elsewhere since, is set again when asked for
cfg '{"mic_devices":{"mp_test_mic":{"level":50}}}'
sleep 0.4
pactl set-source-volume mp_test_mic 100%
cfg '{"mic_devices":{"mp_test_mic":{"level":100}}}'
cfg '{"mic_devices":{"mp_test_mic":{"level":50}}}'
sleep 0.6
sysvol=$(pactl get-source-volume mp_test_mic | awk -F/ 'NR==1 {gsub(/[ %]/, "", $2); print $2}')
check "the same level is set again after it was changed elsewhere ($sysvol %)" "$([ "$sysvol" = 50 ] && echo ok || echo "got $sysvol")"
pactl set-source-volume mp_test_mic 100%
sleep 0.6
check "a level changed elsewhere shows in the state without a window" "$(python3 -c "import json; v=json.load(open('$STATE')).get('mic_level'); print('ok' if v == 100 else v)")"
check "state carries the diagnostics" "$(python3 -c "import json; d=json.load(open('$STATE')).get('mic_diag') or {}; print('ok' if {'floor','hiss','limit','clips','steps'} <= set(d) else d)")"
python3 -c "import json; p='$W/cfg/mixpilot/config.json'; c=json.load(open(p)); c.pop('mic_devices'); json.dump(c, open(p, 'w'))"
sleep 0.4
kill $FEED; FEED=
wait $HOLD

echo "-- clipping microphone"
python3 -c "
import struct,math
def hot(name, amp, secs=20):
    d=b''.join(struct.pack('<ff',v,v) for v in (amp*math.sin(2*math.pi*440*i/48000) for i in range(48000*secs)))
    open('$W/'+name,'wb').write(b'RIFF'+struct.pack('<I',36+len(d))+b'WAVEfmt '+struct.pack('<IHHIIHH',16,3,2,48000,384000,8,32)+b'data'+struct.pack('<I',len(d))+d)
hot('hot.wav', 1.8)
hot('hotter.wav', 40.0)"
vol() { pactl get-source-volume mp_test_mic | awk -F/ 'NR==1 {gsub(/[ %]/, "", $2); print $2}'; }
timeout 14 pw-record --target mixpilot_mic "$W/hold.wav" >/dev/null 2>&1 &
HOLD=$!
feed hot.wav
sleep 2.5
check "auto level off: clipping leaves the input level alone ($(vol) %)" "$([ "$(vol)" = 100 ] && echo ok || echo "got $(vol)")"
cfg '{"mic":{"agc":true}}'
sleep 4
check "auto level on: input turned down until it stops clipping ($(vol) %)" "$(between "$(vol)" 75 82)"
check "turning down shows in the events" "$(grep -Fq 'mic_lowered' "$W/daemon.log" && echo ok || echo missing)"
pactl set-source-volume mp_test_mic 30%
feed hotter.wav
sleep 3
check "still clipping at 30 % ($(level "s['levels']['mic_raw']"))" "$(between "$(level "s['levels']['mic_raw']")" 0.99 2)"
check "never below 30 % ($(vol) %)" "$([ "$(vol)" = 30 ] && echo ok || echo "got $(vol)")"
kill $FEED $HOLD 2>/dev/null; FEED=
wait $HOLD 2>/dev/null
pactl set-source-volume mp_test_mic 100%
cfg '{"mic":{"agc":false}}'

echo "-- mixer"
pw-cat -p --target mp_test_out -P '{ node.name=mp_test_media application.name=mp_test_media }' "$W/tone.wav" >/dev/null 2>&1 &
MEDIA=$!
sleep 1
alone=$(level "s['levels']['media'][0]")
pw-cat -p --target mp_test_out -P '{ node.name=mp_test_chat application.name=mp_test_chat }' "$W/tone.wav" >/dev/null 2>&1 &
CHAT=$!
sleep 1.5
ducked=$(level "s['levels']['media'][0]")
check "ducking: Media steps back while Chat talks ($alone -> $ducked)" "$(near "$ducked" "$(python3 -c "print($alone*0.25)")")"
cfg '{"chat":{"volume":10}}'
sleep 1
check "ducking: a quiet Chat fader still ducks" "$(near "$(level "s['levels']['media'][0]")" "$(python3 -c "print($alone*0.25)")")"
cfg '{"chat":{"volume":100},"duck_db":6}'
sleep 1
check "ducking by 6 dB instead of 12" "$(near "$(level "s['levels']['media'][0]")" "$(python3 -c "print($alone*0.5)")")"
cfg '{"ducking":false,"duck_db":12}'
sleep 1
check "ducking off restores Media" "$(near "$(level "s['levels']['media'][0]")" "$alone")"
kill $CHAT; CHAT=
sleep 0.5
before=$(rms mp_test_out "-P {stream.capture.sink=true}")
cfg '{"eq_presets":{"cut":[0,0,0,0,-12,0,0,0,0,0]},"media":{"eq":"cut"}}'
after=$(rms mp_test_out "-P {stream.capture.sink=true}")
check "own preset -12 dB at 500 Hz on Media lowers a 440 Hz tone ($before -> $after)" "$(less "$after" "$(python3 -c "print($before*0.5)")")"
cfg '{"media":{"eq":"gone"},"chat":{"eq":"cut"}}'
check "unknown preset plays flat, a preset on Chat leaves Media alone" "$(near "$(rms mp_test_out "-P {stream.capture.sink=true}")" "$before")"
cfg '{"media":{"eq":"flat"},"chat":{"eq":"voice"},"eq_edits":{"flat":[0,0,0,0,-12,0,0,0,0,0]}}'
after=$(rms mp_test_out "-P {stream.capture.sink=true}")
check "a tuned built-in preset applies too ($before -> $after)" "$(less "$after" "$(python3 -c "print($before*0.5)")")"
cfg '{"eq_edits":{}}'
cfg '{"media":{"volume":50}}'
day=$(rms mp_test_out "-P {stream.capture.sink=true}")
h=$(date +%-H)
cfg "{\"auto\":true,\"night\":{\"enabled\":true,\"from\":$h,\"to\":$(((h + 1) % 24))}}"
night=$(rms mp_test_out "-P {stream.capture.sink=true}")
check "night mode turns a loud tone down behind a low fader ($day -> $night)" "$(less "$night" "$(python3 -c "print($day*0.7)")")"
cfg '{"night":{"enabled":false},"media":{"volume":100}}'

echo "-- automatic sorting"
check "media tone sits in Media" "$([ "$(links_of mp_test_media)" = "mixpilot_media " ] && echo ok || echo "linked to: $(links_of mp_test_media)")"
pw-cat -p --target mp_test_out -P '{ node.name=mp_test_music application.name=mp_test_music }' "$W/tone.wav" >/dev/null 2>&1 &
MUSIC=$!
sleep 1
# the channels are not linked to the output, so the core hands the device's latency on itself:
# one cycle in the rings and 48 frames of limiter lookahead on top of the null sink's zero
lat=$(pw-dump | python3 -c "
import json,sys
o=json.load(sys.stdin)
n=next(x['id'] for x in o if x.get('info',{}).get('props',{}).get('node.name')=='mp_test_media')
print(next((l.get('minRate') for x in o if x.get('type','').endswith('Port') and x['info']['props'].get('node.id')==n for l in x['info'].get('params',{}).get('Latency',[]) if l.get('direction')=='Input'),'none'))")
check "an app in a channel learns the latency behind it ($lat frames)" "$([ "$lat" = 48 ] && echo ok || echo "minRate $lat")"
check "music tone sits in Music" "$([ "$(links_of mp_test_music)" = "mixpilot_music " ] && echo ok || echo "linked to: $(links_of mp_test_music)")"
check "state file meters Music" "$(python3 -c "import json; s=json.load(open('$STATE')); print('ok' if s['levels']['music'][0] > 0.1 else s['levels'])")"
kill $MUSIC; MUSIC=
cfg '{"rules":[{"match":"mp_test_media","channel":"aux","user":true},{"match":"mp_test_chat","channel":"chat"}]}'
sleep 0.5
check "user rule moves the running app to Aux" "$([ "$(links_of mp_test_media)" = "mixpilot_aux " ] && echo ok || echo "linked to: $(links_of mp_test_media)")"
check "state file lists the app in Aux" "$(python3 -c "
import json; s=json.load(open('$STATE'))
print('ok' if any(a['name']=='mp_test_media' and a['channel']=='aux' for a in s['apps']) else s['apps'])")"
check "state file has events" "$(python3 -c "import json; s=json.load(open('$STATE')); print('ok' if s['events'] else 'none')")"

echo "-- devices"
# a name that looks like a number: pw-dump turns it into one, the registry keeps it text
ODD=$(pactl load-module module-null-sink sink_name=0070 sink_properties=device.description=0070)
# pactl would read 0070 as an index
pw-metadata -n default 0 default.configured.audio.sink '{"name":"0070"}' Spa:String:JSON >/dev/null
pactl set-default-source mp_test_mic
sleep 0.5
devices() { python3 -c "import json; d=json.load(open('$STATE'))['devices']; n=[x['name'] for x in d['sinks']+d['sources']]; print('ok' if $1 else d)"; }
check "outputs and microphones listed, none of Mixpilot's own" "$(devices "'mp_test_out' in n and 'mp_test_mic' in n and not any(x.startswith('mixpilot') for x in n) and not d['duplicate']")"
check "numeric-looking device name stays text" "$(devices "{'name': '0070', 'description': '0070'} in d['sinks']")"
check "system defaults follow the session" "$(devices "d['default_sink'] == '0070' and d['default_source'] == 'mp_test_mic'")"
pactl unload-module "$ODD"
sleep 0.5
check "unplugged default leaves the list and the default" "$(devices "'0070' not in n and d['default_sink'] not in ('', '0070')")"

echo "-- no microphone"
# with every source gone WirePlumber would hand the capture stream an output's monitor: the mix as an echo
timeout 5 pw-record --target mixpilot_mic "$W/hold.wav" >/dev/null 2>&1 &
HOLD=$!
sleep 1
for m in $(pactl list short modules | awk '/module-remap-source/ {print $1}'); do pactl unload-module "$m"; done
sleep 1.5
check "last microphone gone: capture closed, no echo of the output" "$(pw-link -l | grep -q '|-> mixpilot_mic_in:' && echo "linked: $(pw-link -l | grep -B1 '|-> mixpilot_mic_in:' | head -2 | tr '\n' ' ')" || echo ok)"
check "last microphone gone: reported as gone, not as unused" "$(grep -Fq 'mic_gone' "$W/daemon.log" && echo ok || echo missing)"
wait $HOLD

echo "-- nodes removed by PipeWire"
pw-cli destroy "$(nid mixpilot_output)" >/dev/null 2>&1
sleep 3
check "output comes back after PipeWire removed it" "$([ -n "$(nid mixpilot_output)" ] && echo ok || echo gone)"

echo "-- shutdown"
kill $MEDIA; MEDIA=
kill -TERM $D; wait $D; rc=$?; D=
check "clean exit" "$([ $rc = 0 ] && echo ok || echo "rc=$rc")"
sleep 0.5
check "no mixpilot nodes left" "$([ "$(pw-cli ls Node | grep -c 'node.name = "mixpilot_')" = 0 ] && echo ok || echo left)"
check "state file removed" "$([ ! -e "$STATE" ] && echo ok || echo exists)"
# a removed channel cannot be reconnected in place: the core ends with 2 and the app starts a fresh one
XDG_CONFIG_HOME="$W/cfg" $BIN >"$W/daemon2.log" 2>&1 &
D=$!
# nothing plays: the output pauses so the device can suspend, the next sound wakes it
sleep 8
nstate() { pw-dump | python3 -c "import json,sys; print(next((o['info']['state'] for o in json.load(sys.stdin) if o.get('info',{}).get('props',{}).get('node.name')=='$1'),'gone'))"; }
check "5 s of silence: output paused" "$([ "$(nstate mixpilot_output)" = idle ] && echo ok || nstate mixpilot_output)"
# WirePlumber suspends it after its own 5 s of idle
check "5 s of silence: device no longer running" "$([ "$(nstate mp_test_out)" != running ] && echo ok || nstate mp_test_out)"
pw-cat -p --target mixpilot_media "$W/tone.wav" >/dev/null 2>&1 &
MEDIA=$!
sleep 1
woke=$(rms mp_test_out "-P {stream.capture.sink=true}")
check "sound wakes the output ($woke)" "$(less 0.01 "$woke")"
kill $MEDIA; MEDIA=
pw-cli destroy "$(nid mixpilot_game)" >/dev/null 2>&1
i=0
while [ $i -lt 30 ] && kill -0 $D 2>/dev/null; do sleep 0.1; i=$((i + 1)); done
if kill -0 $D 2>/dev/null; then kill $D; wait $D; rc="still running"; else wait $D; rc=$?; fi
D=
check "removed channel: core exits with 2" "$([ "$rc" = 2 ] && echo ok || echo "rc=$rc")"
echo
[ $FAILS = 0 ] && echo "ALL OK" || echo "$FAILS FAILED (log $W/daemon.log)"
exit $FAILS
