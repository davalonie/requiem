// The session's clock (#69): epoch milliseconds that never go back, so changing the time of the
// device neither adds listening time nor takes it away. Forward differences are followed: in some
// browsers the steady clock stops while the computer sleeps.
export function sessionClock(wall = Date.now, steady = () => performance.now()) {
  let offset = wall() - steady();
  return () => {
    const ahead = wall() - steady() - offset;
    if (ahead > 2000) offset += ahead;
    return Math.round(steady() + offset);
  };
}
