using System;
using System.Collections.Generic;
using System.Text;
using InControl;
using UnityEngine;

namespace OC2MacPads
{
    internal sealed class GCInputDevice : InputDevice
    {
        public const int BtnA = 1 << 0, BtnB = 1 << 1, BtnX = 1 << 2, BtnY = 1 << 3;
        public const int BtnLB = 1 << 4, BtnRB = 1 << 5, BtnBack = 1 << 6, BtnStart = 1 << 7;
        public const int BtnL3 = 1 << 8, BtnR3 = 1 << 9;
        public const int BtnDUp = 1 << 10, BtnDDown = 1 << 11, BtnDLeft = 1 << 12, BtnDRight = 1 << 13;

        public readonly int PadId;
        public readonly ControllerKind Kind;
        public int Buttons;
        public readonly float[] Axes = new float[6];
        public bool Seen;
        public GCInputDevice(int padId, ControllerKind kind, string name) : base(name)
        {
            PadId = padId;
            Kind = kind;
            Meta = name;
            Stick(InputControlType.LeftStickLeft, "Left Stick Left");
            Stick(InputControlType.LeftStickRight, "Left Stick Right");
            Stick(InputControlType.LeftStickUp, "Left Stick Up");
            Stick(InputControlType.LeftStickDown, "Left Stick Down");
            Stick(InputControlType.RightStickLeft, "Right Stick Left");
            Stick(InputControlType.RightStickRight, "Right Stick Right");
            Stick(InputControlType.RightStickUp, "Right Stick Up");
            Stick(InputControlType.RightStickDown, "Right Stick Down");
            AddControl(InputControlType.LeftTrigger, "Left Trigger", 0.1f, 1f);
            AddControl(InputControlType.RightTrigger, "Right Trigger", 0.1f, 1f);
            AddControl(InputControlType.DPadUp, "DPad Up");
            AddControl(InputControlType.DPadDown, "DPad Down");
            AddControl(InputControlType.DPadLeft, "DPad Left");
            AddControl(InputControlType.DPadRight, "DPad Right");
            AddControl(InputControlType.Action1, "A");
            AddControl(InputControlType.Action2, "B");
            AddControl(InputControlType.Action3, "X");
            AddControl(InputControlType.Action4, "Y");
            AddControl(InputControlType.LeftBumper, "Left Bumper");
            AddControl(InputControlType.RightBumper, "Right Bumper");
            AddControl(InputControlType.LeftStickButton, "Left Stick Button");
            AddControl(InputControlType.RightStickButton, "Right Stick Button");
            AddControl(InputControlType.Back, "Back");
            AddControl(InputControlType.Start, "Start");
        }

        private void Stick(InputControlType type, string handle)
        {
            AddControl(type, handle, 0.2f, 0.95f);
        }

        private void Btn(InputControlType type, int mask, ulong tick, float dt)
        {
            GetControl(type).UpdateWithState((Buttons & mask) != 0, tick, dt);
        }

        private void Axis(InputControlType neg, InputControlType pos, float v, ulong tick, float dt)
        {
            GetControl(neg).UpdateWithValue(Mathf.Max(0f, -v), tick, dt);
            GetControl(pos).UpdateWithValue(Mathf.Max(0f, v), tick, dt);
        }

        public override void Update(ulong tick, float dt)
        {
            Axis(InputControlType.LeftStickLeft, InputControlType.LeftStickRight, Axes[0], tick, dt);
            Axis(InputControlType.LeftStickDown, InputControlType.LeftStickUp, Axes[1], tick, dt);
            Axis(InputControlType.RightStickLeft, InputControlType.RightStickRight, Axes[2], tick, dt);
            Axis(InputControlType.RightStickDown, InputControlType.RightStickUp, Axes[3], tick, dt);
            GetControl(InputControlType.LeftTrigger).UpdateWithValue(Axes[4], tick, dt);
            GetControl(InputControlType.RightTrigger).UpdateWithValue(Axes[5], tick, dt);
            Btn(InputControlType.DPadUp, BtnDUp, tick, dt);
            Btn(InputControlType.DPadDown, BtnDDown, tick, dt);
            Btn(InputControlType.DPadLeft, BtnDLeft, tick, dt);
            Btn(InputControlType.DPadRight, BtnDRight, tick, dt);
            Btn(InputControlType.Action1, BtnA, tick, dt);
            Btn(InputControlType.Action2, BtnB, tick, dt);
            Btn(InputControlType.Action3, BtnX, tick, dt);
            Btn(InputControlType.Action4, BtnY, tick, dt);
            Btn(InputControlType.LeftBumper, BtnLB, tick, dt);
            Btn(InputControlType.RightBumper, BtnRB, tick, dt);
            Btn(InputControlType.LeftStickButton, BtnL3, tick, dt);
            Btn(InputControlType.RightStickButton, BtnR3, tick, dt);
            Btn(InputControlType.Back, BtnBack, tick, dt);
            Btn(InputControlType.Start, BtnStart, tick, dt);
        }
    }

    internal sealed class GCDeviceManager : InputDeviceManager
    {
        private const int MaxPads = 8;

        private readonly int[] meta = new int[MaxPads * 3];
        private readonly float[] axes = new float[MaxPads * 6];
        private readonly Dictionary<int, GCInputDevice> byId = new Dictionary<int, GCInputDevice>();
        private readonly List<int> gone = new List<int>();
        private static readonly int[] probeMeta = new int[MaxPads * 3];
        private static readonly float[] probeAxes = new float[MaxPads * 6];
        private static readonly string[] probeNames = new string[MaxPads];

        internal static bool HasBridgedController(string joystick, string[] joysticks)
        {
            if (Native.Poll == null)
                return false;
            try
            {
                int count = Native.Poll(probeMeta, probeAxes, MaxPads);
                for (int i = 0; i < count; i++)
                    probeNames[i] = NameOf(probeMeta[i * 3]);

                for (int i = 0; i < count; i++)
                {
                    var kind = (ControllerKind)probeMeta[i * 3 + 1];
                    string name = probeNames[i];
                    if (!GameplayLayout.MatchesLegacyJoystick(joystick, name, kind))
                        continue;

                    int bridgedCount = 0;
                    for (int j = 0; j < count; j++)
                    {
                        if (probeMeta[j * 3 + 1] == (int)kind &&
                            string.Equals(probeNames[j], name, StringComparison.OrdinalIgnoreCase))
                            bridgedCount++;
                    }
                    if (GameplayLayout.ReplacesLegacyJoystick(joystick, joysticks, name, kind, bridgedCount))
                        return true;
                }
            }
            catch (Exception error)
            {
                Debug.LogWarning("[OC2MacPads] Unable to check for an existing controller: " + error.Message);
            }
            return false;
        }

        internal static void Install()
        {
            if (!InputManager.HasDeviceManager<GCDeviceManager>())
            {
                InputManager.AddDeviceManager(new GCDeviceManager());
            }
        }

        public override void Update(ulong updateTick, float deltaTime)
        {
            if (Native.Poll == null)
            {
                return;
            }
            int n;
            try
            {
                n = Native.Poll(meta, axes, MaxPads);
            }
            catch (Exception ex)
            {
                Native.Disable();
                foreach (GCInputDevice device in byId.Values)
                    InputManager.DetachDevice(device);
                Destroy();
                Plugin.ReconcileLegacyJoysticks();
                Debug.LogError("[OC2MacPads] poll failed: " + ex);
                return;
            }
            bool connectionsChanged = false;
            foreach (KeyValuePair<int, GCInputDevice> kv in byId)
            {
                kv.Value.Seen = false;
            }
            for (int i = 0; i < n; i++)
            {
                int id = meta[i * 3];
                GCInputDevice dev;
                if (!byId.TryGetValue(id, out dev))
                {
                    dev = new GCInputDevice(id, (ControllerKind)meta[i * 3 + 1], NameOf(id));
                    byId.Add(id, dev);
                    connectionsChanged = true;
                    devices.Add(dev);
                    InputManager.AttachDevice(dev);
                    Debug.Log("[OC2MacPads] attached controller type " + dev.Kind);
                }
                dev.Seen = true;
                dev.Buttons = meta[i * 3 + 2];
                Array.Copy(axes, i * 6, dev.Axes, 0, 6);
            }
            gone.Clear();
            foreach (KeyValuePair<int, GCInputDevice> kv in byId)
            {
                if (!kv.Value.Seen)
                {
                    gone.Add(kv.Key);
                }
            }
            for (int i = 0; i < gone.Count; i++)
            {
                connectionsChanged = true;
                GCInputDevice dev = byId[gone[i]];
                byId.Remove(gone[i]);
                devices.Remove(dev);
                InputManager.DetachDevice(dev);
                Debug.Log("[OC2MacPads] detached controller type " + dev.Kind);
            }
            if (connectionsChanged)
                Plugin.ReconcileLegacyJoysticks();
        }

        private static string NameOf(int id)
        {
            byte[] buf = new byte[128];
            int len = Native.Name(id, buf, buf.Length);
            return (len > 0) ? Encoding.UTF8.GetString(buf, 0, len) : "Game Controller";
        }

        public override void Destroy()
        {
            byId.Clear();
            devices.Clear();
        }
    }
}
