/** 播放两声短促提示音，用于验证码 / 待人工接管提醒。 */
export async function playCaptchaAlert(): Promise<void> {
  if (typeof window === 'undefined' || typeof AudioContext === 'undefined') return;
  const context = new AudioContext();
  try {
    await context.resume();
    const oscillator = context.createOscillator();
    const volume = context.createGain();
    const start = context.currentTime;
    oscillator.frequency.setValueAtTime(520, start);
    oscillator.frequency.setValueAtTime(660, start + 0.13);
    volume.gain.setValueAtTime(0, start);
    volume.gain.linearRampToValueAtTime(0.15, start + 0.04);
    volume.gain.linearRampToValueAtTime(0, start + 0.28);
    oscillator.connect(volume).connect(context.destination);
    oscillator.onended = () => { void context.close(); };
    oscillator.start(start);
    oscillator.stop(start + 0.29);
  } catch (error) {
    void context.close();
    throw error;
  }
}
