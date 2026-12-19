# Preset format

A preset is a text file in [JSON](https://www.json.org), encoded in UTF-8, with the extension `.tonalalloy`. Other programs may read and write it.

```json
{
  "format": "Tonal Alloy preset",
  "version": 1,
  "Output Gain": -1.5,
  "Gain Scale": 100.0,
  "Invert Polarity": "Off",
  "Bands": [
    {
      "Band": 1,
      "State": "On",
      "Type": "High Pass",
      "Slope": "48 dB/oct",
      "Channels": "Stereo",
      "Frequency": 30.5,
      "Gain": 0.0,
      "Q": 0.707
    }
  ]
}
```

## Settings

| Name | Value |
|---|---|
| Output Gain | -30 to 30, in dB |
| Gain Scale | -100 to 200, in percent |
| Invert Polarity | Off, On |
| Output Channels | Stereo, Left, Right, Mid, Side. Left out when it is Stereo. |
| Parallel Form | Off, On. Tonal Alloy leaves it out when it is off, because the first versions do not know it. |
| Lookahead | 0 to 20, in ms. The same holds for 0. |
| Phase | Minimum, Linear. The same holds for Minimum. |
| Linear Phase Resolution | Low, Medium, High, Very High. The same holds for Medium. |
| Linear Phase Dynamics | Off, On. The same holds for Off. |
| Loudness Compensation | Off, On. The same holds for Off. |
| Bands | A list of the bands in use, in any order |

Each band:

| Name | Value |
|---|---|
| Band | 1 to 24, required, each number at most once |
| State | On, Bypassed, Off. Without it the band is on. |
| Type | Bell, Low Shelf, Low Pass, High Shelf, High Pass, Notch, Band Pass, Tilt Shelf, Flat Tilt, All Pass, Flat Gain |
| Slope | 6 dB/oct, 12 dB/oct, 24 dB/oct, 36 dB/oct, 48 dB/oct, 72 dB/oct, 96 dB/oct |
| Channels | Stereo, Left, Right, Mid, Side |
| Frequency | 10 to 160000, in Hz |
| Gain | -30 to 30, in dB |
| Q | 0.025 to 25 |
| Dynamics | Off, Bypassed, On |
| Target Gain | -30 to 30, in dB |
| Threshold Mode | Manual, Automatic |
| Threshold Reference | Absolute, Relative |
| Threshold, Relative Threshold | -80 to 0, in dB |
| Threshold Offset | -12 to 12, in dB |
| Knee | 0 to 32, in dB |
| Knee Scale | 0 to 200, in percent |
| Attack | 0 to 1000, in ms |
| Release | 0 to 5000, in ms |
| Smoothness, RMS Mix | 0 to 100, in percent |
| RMS Length | 0 to 40, in ms |
| Detector Source | Internal, External |
| Detector Channels | As Channels |
| Detector Link | Sum, Average, Maximum |
| Detector Filter | Own, Like Band |
| Detector Type | Band Pass, Low Pass, High Pass, Everything |
| Detector Slope, Detector Frequency, Detector Q | As Slope, Frequency and Q |
| Spectral Dynamics | Off, On |
| Spectral Threshold | 0 to 24, in dB |
| Spectral Width | 0.05 to 1, in octaves |
| Strength | 0 to 100, in percent. For low and high passes. Tonal Alloy leaves it out at 100. |

## Rules

- `format`, `version` and `Bands` are required. A setting that is left out has its default. Tonal Alloy leaves out the dynamics of a static band as long as they have their defaults.
- Numbers are JSON numbers without a unit, in double precision. Export and import change no digit.
- A preset replaces all bands. Those it does not contain are off afterwards.
- The bypass of the whole equalizer is not in a preset and stays as it is.
- The editor reports settings it does not know and values that are not possible. The first are skipped, and the second become the nearest possible value or keep the default.
- New versions may add settings and choices. `version` only goes up when older editors would misunderstand the file. They refuse it then.

## Presets of ZL Equalizer 2

ZL Equalizer 2 saves its presets as `.json` files, on Windows in `%APPDATA%\ZL Audio\ZL Equalizer 2\Presets`. The same import reads them. The settings of each band and its dynamics mean the same in both, and so do the output gain, gain scale, polarity, parallel form, lookahead and output channels, and the pass scale, which is called Strength here. The external sidechain is one switch there, and becomes the detector source of every dynamic band.

These have no equivalent yet. The import reports them where they change the sound:

| There | Here |
|---|---|
| Matched and mixed phase | Minimum phase |
| Zero phase | Linear phase at the resolution Medium. There, the phase is only corrected in full above 190 Hz. |
| Static gain compensation | Loudness compensation, which estimates the loudness in another way |
| Auto gain compensation | No compensation |

The other settings are not taken over, and not reported: the analyzer, the window, the bypass, and the dynamics settings of bands that are not dynamic.

The import was written from the source code of ZL Equalizer 2 at the commit in [ATTRIBUTION.md](../ATTRIBUTION.md), and is tested with a preset that this code wrote. [What matches ZL Equalizer 2](zl-parity.md) says how close the sound is. Numbers are rounded to three decimals, because single precision stores 9.14 as 9.139999.
