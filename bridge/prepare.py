"""Use the installed official Haru package, not an imitation of its preprocessing."""
import sys, json
from haru.audio import load_audio, prepare_reference, save_audio, SAMPLE_RATE
if __name__ == '__main__':
    if len(sys.argv) != 3:
        raise SystemExit('usage: prepare.py INPUT OUTPUT')
    audio = prepare_reference(load_audio(sys.argv[1]))
    seconds = len(audio) / SAMPLE_RATE
    if 3 <= seconds <= 180:
        save_audio(sys.argv[2], audio)
    print(json.dumps({'seconds': seconds}))
