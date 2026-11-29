using System;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using BepInEx;
using HarmonyLib;
using InControl;
using UnityEngine;

namespace OC2MacPads
{
    [BepInPlugin(PluginId, "OC2 Mac Controllers", "1.0.0")]
    public sealed class Plugin : BaseUnityPlugin
    {
        private const string PluginId = "local.oc2modmanager.maccontrollers";
        private const string LegacyAssembly = "OC2MacPads";
        private static bool switchLayout;
        private static FieldInfo legacyDevices;
        private static FieldInfo legacyNames;
        private static Func<UnityInputDevice, int> joystickId;
        private static Action<UnityInputDeviceManager, int, string> detectJoystick;
        private static Func<ControlPadInput.PadNum, StandardActionSet> getActionSet;

        private void Awake()
        {
            if (Application.platform != RuntimePlatform.OSXPlayer)
                return;
            if (Array.Exists(typeof(InputManager).Assembly.GetReferencedAssemblies(), item => item.Name == LegacyAssembly))
            {
                Logger.LogWarning("The legacy controller patch is installed. Restore the original game assembly first.");
                return;
            }
            if (InputManager.IsSetup)
            {
                Logger.LogWarning("InControl was already initialized. Leaving the game's input devices unchanged.");
                return;
            }

            var harmony = new Harmony(PluginId);
            try
            {
                string directory = Path.GetDirectoryName(Info.Location);
                string config = Path.Combine(directory, "layout");
                switchLayout = File.Exists(config) && File.ReadAllText(config).Trim() == "switch";
                Native.Initialize(Path.Combine(directory, "libOC2GCPad.dylib"));

                if (switchLayout)
                {
                    var padLookup = AccessTools.Method(typeof(PCPadInputProvider), "GetActionSet",
                        new[] { typeof(ControlPadInput.PadNum) });
                    getActionSet = (Func<ControlPadInput.PadNum, StandardActionSet>)Delegate.CreateDelegate(
                        typeof(Func<ControlPadInput.PadNum, StandardActionSet>), padLookup);

                    var buttons = AccessTools.Method(typeof(GameInputConfig), "GetRealButtons",
                        new[] { typeof(PlayerGameInput), typeof(AmbiPadButton) });
                    harmony.Patch(buttons, postfix: Hook("RemapButtons"));
                }
                var setup = AccessTools.Method(typeof(InputManager), "SetupInternal");
                harmony.Patch(setup, postfix: Hook("AfterInputSetup"));
                var legacy = AccessTools.Method(typeof(UnityInputDeviceManager), "DetectJoystickDevice",
                    new[] { typeof(int), typeof(string) });
                legacyDevices = AccessTools.Field(typeof(InputDeviceManager), "devices");
                legacyNames = AccessTools.Field(typeof(UnityInputDeviceManager), "joystickNames");
                joystickId = (Func<UnityInputDevice, int>)Delegate.CreateDelegate(typeof(Func<UnityInputDevice, int>),
                    AccessTools.PropertyGetter(typeof(UnityInputDevice), "JoystickId"));
                detectJoystick = (Action<UnityInputDeviceManager, int, string>)Delegate.CreateDelegate(
                    typeof(Action<UnityInputDeviceManager, int, string>), legacy);
                harmony.Patch(legacy, prefix: Hook("AllowLegacyJoystick"));
                Logger.LogInfo("GameController input enabled.");
            }
            catch (Exception error)
            {
                harmony.UnpatchSelf();
                Logger.LogError("Could not initialize GameController input: " + error);
            }
        }

        private static HarmonyMethod Hook(string name)
        {
            return new HarmonyMethod(typeof(Plugin).GetMethod(name, BindingFlags.Static | BindingFlags.NonPublic));
        }

        private static bool AllowLegacyJoystick(string __1, string[] ___joystickNames)
        {
            return !GCDeviceManager.HasBridgedController(__1, ___joystickNames);
        }

        // Unity and GameController may notice a hotplug in either order. Revisit
        // only the matching legacy joysticks so other players retain their devices.
        internal static void ReconcileLegacyJoysticks()
        {
            var manager = InputManager.GetDeviceManager<UnityInputDeviceManager>();
            if (manager == null)
                return;

            var joysticks = (string[])legacyNames.GetValue(manager);
            var devices = (List<InputDevice>)legacyDevices.GetValue(manager);
            int limit = Math.Min(joysticks.Length, UnityInputDevice.MaxDevices);
            for (int index = devices.Count - 1; index >= 0; index--)
            {
                var device = devices[index] as UnityInputDevice;
                if (device == null)
                    continue;

                int id = joystickId(device);
                if (id > 0 && id <= limit && GCDeviceManager.HasBridgedController(joysticks[id - 1], joysticks))
                {
                    devices.RemoveAt(index);
                    InputManager.DetachDevice(device);
                }
            }

            for (int index = 0; index < limit; index++)
            {
                string name = joysticks[index];
                if (!string.IsNullOrEmpty(name) && !GCDeviceManager.HasBridgedController(name, joysticks))
                    detectJoystick(manager, index + 1, name);
            }
        }

        private static void AfterInputSetup(bool __result)
        {
            if (__result)
                GCDeviceManager.Install();
        }

        private static void RemapButtons(PlayerGameInput __0, AmbiPadButton __1, ref ControlPadInput.ButtonIdentifier[] __result)
        {
            if (__1 > AmbiPadButton.Four || __0.Side != PadSide.Both || __result.Length == 0)
                return;
            var pad = getActionSet(__0.Pad)?.Device as GCInputDevice;
            if (pad == null)
                return;

            ControlPadInput.Button original = __result[0].button;
            ControlPadInput.Button mapped = GameplayLayout.Resolve(original, __1, __0.Side, pad.Kind, switchLayout);
            if (original != mapped)
                __result = new[] { new ControlPadInput.ButtonIdentifier(__0.Pad, mapped) };
        }
    }
}
