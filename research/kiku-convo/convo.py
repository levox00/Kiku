"""CPU-only inference for Kiku Convo. Reads only the context supplied per request."""
import os
for var in ("OPENBLAS_NUM_THREADS", "OMP_NUM_THREADS", "MKL_NUM_THREADS"):
    os.environ[var] = "1"

import hashlib
import json
import re
from pathlib import Path
import numpy as np
from features import features, sentence


def sigmoid(v):
    return 1 / (1 + np.exp(-np.clip(v, -40, 40)))


class Model:
    def __init__(self, path):
        path = Path(path)
        meta = json.loads((path/'model.json').read_text('utf8'))
        weights = path/'weights.npz'
        if hashlib.sha256(weights.read_bytes()).hexdigest() != meta['checkpoint_sha256']:
            raise ValueError('Checkpoint mismatch')
        with np.load(weights, allow_pickle=False) as archive:
            self.w = dict(archive)
        self.vocab = meta['vocab']
        self.known = set(meta.get('known', []))
        self.labels = meta['labels']
        # Export parity with the training implementation, including PyTorch GRU gate order.
        text, acts, first = meta['parity']
        h, scores = self.encode(text)
        _, logits = self.step(h, h, 1)
        if not (np.allclose(scores, acts, atol=1e-4) and np.allclose(logits, first, atol=1e-4)):
            raise ValueError('Runtime and training logits differ')

    def supported(self, text):
        tokens = set(re.findall(r"[\w']+", text.lower())) - {
            'ich','du','das','der','die','einen','den','ein','ist','es','wie','was','eine',
            'mir','mich','kiku','mal','bitte','dir','und','an','zu','in','so','für','wieso'}
        return not self.known or not tokens or len(tokens & self.known) >= max(1,len(tokens)*.34)

    def linear(self, name, x):
        return self.w[name+'.weight'] @ x + self.w[name+'.bias']

    def encode(self, text):
        f = features(text)
        bag = self.w['bag.weight'][f]
        if 'bag.scale' in self.w:
            bag = bag * self.w['bag.scale'][f]
        x = bag.sum(0) / np.float32(len(f)**0.5)
        h = np.tanh(self.linear('encode', x))
        logits = self.linear('act', h)
        if 'condition.weight' in self.w:
            h = np.tanh(.25*h+self.w['condition.weight'][logits.argmax()])
        return h, logits

    def step(self, context, h, token):
        x = np.concatenate((self.w['embed.weight'][token], context))
        i = self.w['decode.weight_ih_l0'] @ x + self.w['decode.bias_ih_l0']
        j = self.w['decode.weight_hh_l0'] @ h + self.w['decode.bias_hh_l0']
        ir, iz, inn = np.split(i, 3)
        hr, hz, hn = np.split(j, 3)
        z = sigmoid(iz+hz)
        new = (1-z)*np.tanh(inn+sigmoid(ir+hr)*hn) + z*h
        return new, self.linear('head', new)

    def infer(self, text):
        context, scores = self.encode(text)
        index = int(scores.argmax())
        conf = float(1/np.exp(scores-scores[index]).sum())
        h, token, result = context, 1, []
        for _ in range(36):
            h, logits = self.step(context, h, token)
            token = int(logits[2:].argmax())+2
            if token == 2:
                return self.labels[index], conf, sentence(result)
            result.append(self.vocab[token])
        return self.labels[index], conf, ''


TOOLS = {'poll', 'teams', 'private', 'nickname', 'join'}
NEG = re.compile(r'\b(?:nicht|kein\w*|ohne|niemals|nein|abbrechen|stop\w*|zitat|sagte|gesagt|sagt|sagen|gefragt|wollte|verboten|niemand|niemanden|meinte|wenn|würde\w*|angeblich|nur spaß|beispiel|vielleicht|oder nicht|ignorier\w*)\b|["„“”«»<>@]|\n', re.I)
LITERAL = r"[\wÄÖÜäöüß][\w '+-]{0,39}"
FACTS = {
    'drink': ('lieblingsgetränk', 'lieblingsdrink', 'favorite drink', 'favourite drink'),
    'mygame': ('lieblingsspiel', 'lieblingsgame', 'favorite game'),
    'myname': ('name', 'spitzname', 'nickname', 'preferred name'),
    'food': ('lieblingsessen', 'lieblingsgericht', 'favorite food'),
    'mycolor': ('lieblingsfarbe', 'favorite color', 'favourite colour'),
}
UNKNOWN = 'Das weiß ich von dir noch nicht.'
CLARIFY = 'Was genau meinst du?'


def slots(text):
    """Copy literal arguments, never take IDs or permissions from model output."""
    out = {}
    q = re.sub(r'(?:\s+bitte)?[.!?]*$', '', text.strip(), flags=re.I)
    m = re.search(r'(?:[:]|zwischen|über|mit)\s*('+LITERAL+r')\s+(?:oder|und)\s+('+LITERAL+r')(?: abstimmen)?$', q, re.I)
    if m:
        a, b = [v.strip() for v in m.groups()]
        b = re.sub(r' abstimmen$', '', b, flags=re.I)
        if a and b and a.casefold() != b.casefold() and not re.search(r'\b(oder|und)\b', a+' '+b, re.I):
            out.update(a=a, b=b)
    m = re.search(r'(?:spitznamen (?:zu )?|nickname (?:zu|auf) |nenn mich (?:ab jetzt )?|ich heiße |ich trinke (?:gern|gerne|am liebsten) |ich (?:zocke|spiele) (?:gerade|heute) |mein\w* lieblings\w+ ist )('+LITERAL+r')$', q, re.I)
    if m:
        out['item'] = m[1].strip()
    return out


def proposal(text, label, conf, allowed):
    if label not in TOOLS.intersection(allowed) or conf < 0.72 or NEG.search(text):
        return None
    # Positive imperative evidence is required even for a confident model.
    command = re.sub(r'^(?:(?:hey|hi|hallo|kiku|bitte|also|ok|okay|du|kurz|mal|kannst du|könntest du)[ ,!]+\s*)+', '', text.strip(), flags=re.I)
    if not re.match(r'^(?:mache?|erstelle?|starte?|teile?|lose?|mische?|lass|komm|trete|joine?|ändere|gib|nenn|setze|eine (?:umfrage|abstimmung)|wir brauchen|über)\b',command,re.I):
        return None
    if re.search(r'[;]|(?:[.!?]\s+\w)|\b(?:dann|danach|außerdem|sowie|sollte|könnte|schon|gemacht|vorhin|doch nicht)\b',command,re.I):
        return None
    intents = re.findall(r'\b(?:umfrage|voting|abstimmung|teams|spitznamen|nickname|call|sprachkanal|sprachraum)\b', text, re.I)
    if len(intents) > 1 or re.search(r'\b(?:gestern|damals|früher|gab es|gesehen|hörte|wieso|warum|fragte|zuvor|erzählte|gelesen|hätte)\b',text,re.I):
        return None
    data = slots(text)
    out = {'action':label}
    if label == 'poll' and 'a' in data and re.search(r'\b(umfrage|abstimm\w*|voting)\b', text, re.I):
        out.update(question='Was wählt ihr?', options=[data['a'], data['b']])
    elif label == 'nickname' and 'item' in data and re.search(r'\b(mein\w* (spitznamen|nickname)|nenn mich|gib mir den spitznamen)\b', text, re.I):
        out['name'] = data['item']
    elif label == 'private' and re.search(r'\b(privat\w*)\s+(sprach)?(raum|kanal)\b', text, re.I):
        out.update(name='', group=bool(re.search(r'\b(uns|wir)\b', text, re.I)))
    elif label == 'teams' and re.search(r'\b(teil\w*|misch\w*|lose|erstell\w*|mach\w*)\b.*\bteams\b', text, re.I):
        pass
    elif label == 'join' and re.search(r'\b(komm|trete|join\w*)\b.*(call|kanal|voicechat|sprachchat)', text, re.I):
        pass
    else:
        return None
    return out


def fact_for(label, facts):
    """Only typed, unambiguous fields supplied by Kiku for this listener."""
    matches = set()
    for line in facts:
        key, _, value = line.partition(': ')
        if key.strip().lower() in FACTS[label] and re.fullmatch(LITERAL, value):
            matches.add(value)
    return next(iter(matches)) if len(matches)==1 else None


def answer(model, text, facts=(), previous='', allowed=()):
    label, conf, phrase = model.infer(text)
    if not model.supported(text) and label not in TOOLS:
        return label, CLARIFY, None
    action = proposal(text, label, conf, allowed)
    fields = slots(text)
    if label in FACTS:
        fact = fact_for(label, facts)
        if not fact or conf < .55 or '@fact' not in phrase:
            return label, UNKNOWN, None
        fields['fact'] = fact
    if label == 'repeat' and previous and len(previous) < 160 and not re.search(r'[<>{}@]', previous):
        fields['previous'] = previous.rstrip('.!?')
    if label == 'clarify':
        return label, CLARIFY, None
    if label in TOOLS and NEG.search(text):
        return label, 'Okay, ich unternehme nichts.', None
    if label in TOOLS and not proposal(text, label, conf, TOOLS):
        return label, CLARIFY, None
    if conf < .48 or not phrase:
        return label, CLARIFY, None
    for name, value in fields.items():
        phrase = phrase.replace('@'+name, value)
    if '@' in phrase:
        phrase = CLARIFY
    return label, phrase, action
