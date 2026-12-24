// t6-23: the stored microphone is the device's id (AudioDevice.index), which dictation opens by.
// A name stored before t6-23 still finds its device until the core migrates it on the next start.
import { describe, expect, it } from "vitest";
import { findMic, micLabel } from "./microphone";

const desk = { index: "{0.0.1.00000000}.{aaaa}", name: "Desk microphone", is_default: true };
const usb = { index: "{0.0.1.00000000}.{bbbb}", name: "USB headset", is_default: false };
const devices = [desk, usb];

describe("findMic", () => {
  it("finds a device by its id", () => {
    expect(findMic(usb.index, devices)).toBe(usb);
  });
  it("finds a device by a legacy stored name", () => {
    expect(findMic("USB headset", devices)).toBe(usb);
  });
  it("prefers the id when a name happens to equal another device's id", () => {
    const odd = { index: "USB headset", name: "Odd one", is_default: false };
    expect(findMic("USB headset", [usb, odd])).toBe(odd);
  });
  it("finds nothing for the default, an empty value, or an unplugged device", () => {
    for (const v of ["default", "Default", "", null, undefined, "{gone}"]) expect(findMic(v, devices)).toBeUndefined();
  });
});

describe("micLabel", () => {
  it("names the device, never its id", () => {
    expect(micLabel(usb.index, devices)).toBe("USB headset");
    expect(micLabel("USB headset", devices)).toBe("USB headset");
  });
  it("is null for the default", () => {
    for (const v of ["default", "Default", "", null, undefined]) expect(micLabel(v, devices)).toBeNull();
  });
  it("keeps an unplugged device's stored value, as there's no name to show", () => {
    expect(micLabel("Old webcam", devices)).toBe("Old webcam");
  });
});
