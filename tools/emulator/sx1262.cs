// The SX1262 radio of a board, on https://github.com/MeshBench/virtual-sx1262.
using System;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using Antmicro.Renode.Core;
using Antmicro.Renode.Logging;
using Antmicro.Renode.Peripherals.SPI;
using Antmicro.Renode.Peripherals.Timers;

namespace Antmicro.Renode.Peripherals.Terp
{
    /// Inputs: 0 is chip select, 1 is reset, both active low.
    public class VirtualSx1262 : ISPIPeripheral, IGPIOReceiver
    {
        public VirtualSx1262(IMachine machine)
        {
            Dio1 = new GPIO();
            Busy = new GPIO();
            var library = NativeLibrary.Load(Environment.GetEnvironmentVariable("VIRTUAL_SX1262"));
            NativeLibrary.SetDllImportResolver(Assembly.GetExecutingAssembly(), (name, _, __) => name == "sx1262" ? library : IntPtr.Zero);
            onDio1 = (_, level) => Dio1.Set(level != 0);
            clock = new LimitTimer(machine.ClockSource, 1000, this, "clock", 1, enabled: true, eventEnabled: true, autoUpdate: true);
            clock.LimitReached += Tick;
            Start();
        }

        public void Reset()
        {
            // Its power and reset line are pins of the board.
        }

        public byte Transmit(byte data)
        {
            return vsx_spi_byte(chip, data);
        }

        public void FinishTransmission()
        {
            // Renode calls this after each part of an exchange; chip select tells its end.
        }

        public void OnGPIO(int number, bool value)
        {
            if(number == 0 && value != select)
            {
                select = value;
                if(value)
                {
                    vsx_spi_end(chip);
                    Tick0();
                }
                else
                {
                    vsx_spi_begin(chip);
                }
            }
            else if(number == 1 && !value && running)
            {
                vsx_destroy(chip);
                Dio1.Unset();
                Start();
            }
            else if(number == 1)
            {
                running = value;
            }
        }

        /// A packet in hex reaches the antenna.
        public void Hear(string hex, float snr = 8)
        {
            var frame = Convert.FromHexString(hex);
            vsx_set_last_signal(chip, -80, snr);
            vsx_deliver_frame(chip, frame, (UIntPtr)frame.Length);
        }

        /// The packets sent since the last time, in hex.
        public string Sent()
        {
            var text = string.Join(" ", sent);
            sent.Clear();
            return text;
        }

        /// Whether its time goes on. Without it, long waits pass faster.
        public bool Ticking { get => clock.Enabled; set => clock.Enabled = value; }

        public GPIO Dio1 { get; }
        public GPIO Busy { get; }

        private void Start()
        {
            chip = vsx_create();
            vsx_set_dio1_callback(chip, onDio1, IntPtr.Zero);
            vsx_tick(chip, now);
        }

        private void Tick()
        {
            now++;
            vsx_tick(chip, now);
            Tick0();
            if(airtime > 0 && --airtime == 0)
            {
                vsx_transmit_finished(chip);
            }
        }

        private void Tick0()
        {
            var frame = new byte[256];
            var length = (int)vsx_take_tx(chip, frame, (UIntPtr)frame.Length);
            if(length > 0)
            {
                sent.Add(Convert.ToHexString(frame, 0, length));
                airtime = Math.Max(1, vsx_est_airtime_ms(chip, length));
            }
            Busy.Set(vsx_busy(chip) != 0);
        }

        private readonly LimitTimer clock;
        private readonly Dio1Changed onDio1;
        private readonly System.Collections.Generic.List<string> sent = new System.Collections.Generic.List<string>();
        private IntPtr chip;
        private ulong now;
        private uint airtime;
        private bool select = true;
        private bool running;

        [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
        private delegate void Dio1Changed(IntPtr user, int asserted);

        [DllImport("sx1262")] private static extern IntPtr vsx_create();
        [DllImport("sx1262")] private static extern void vsx_destroy(IntPtr chip);
        [DllImport("sx1262")] private static extern void vsx_set_dio1_callback(IntPtr chip, Dio1Changed fn, IntPtr user);
        [DllImport("sx1262")] private static extern void vsx_spi_begin(IntPtr chip);
        [DllImport("sx1262")] private static extern byte vsx_spi_byte(IntPtr chip, byte data);
        [DllImport("sx1262")] private static extern void vsx_spi_end(IntPtr chip);
        [DllImport("sx1262")] private static extern int vsx_busy(IntPtr chip);
        [DllImport("sx1262")] private static extern void vsx_tick(IntPtr chip, ulong now);
        [DllImport("sx1262")] private static extern void vsx_deliver_frame(IntPtr chip, byte[] frame, UIntPtr length);
        [DllImport("sx1262")] private static extern void vsx_transmit_finished(IntPtr chip);
        [DllImport("sx1262")] private static extern UIntPtr vsx_take_tx(IntPtr chip, byte[] frame, UIntPtr size);
        [DllImport("sx1262")] private static extern void vsx_set_last_signal(IntPtr chip, float rssi, float snr);
        [DllImport("sx1262")] private static extern uint vsx_est_airtime_ms(IntPtr chip, int length);
    }
}
