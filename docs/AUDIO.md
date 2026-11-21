# Audio primitives

Audio follows the same split as geometry: source samples and playback state are engine data, while the output device is a backend. `AudioClip` stores normalized interleaved mono/stereo frames; the first decoder accepts PCM WAV at 8/16/24/32 bits and float32. `Voice` holds a clip reference, sample cursor, rate, gain, looping, and optional spatial settings. `AudioListener` supplies the listener pose.

`mix_stereo` linearly resamples active voices into a stereo block, applies distance attenuation and equal-power panning to spatial voices, and returns interleaved frame pairs. The current mixer is a small CPU reference path; output-device selection, streaming decode, filters, buses, and reverb are not implemented yet.
