// Where a swipe would land (#16), so the song that comes in can be drawn before letting go.

/** The queue index the web player's next() (step 1) or prev() (step -1) would play, or -1 when it would not
 * change song: the same rules as playerStore's next and prev (shuffle order, repeat all, and Previous after 3 s
 * starting the song again). */
export function webStepIndex({index, length, shuffled = [], shufflePos = -1, shuffle = false, repeat = 'off', elapsed = 0}, step) {
  if (!(length > 1) || index < 0) return -1;
  if (step < 0 && elapsed > 3) return -1;
  if (shuffle && shuffled.length) {
    if (step > 0) return shufflePos < shuffled.length - 1 ? shuffled[shufflePos + 1] : repeat === 'all' ? shuffled[0] : -1;
    return shufflePos > 0 ? shuffled[shufflePos - 1] : -1;
  }
  if (step > 0) return index < length - 1 ? index + 1 : repeat === 'all' ? 0 : -1;
  return index > 0 ? index - 1 : -1;
}
