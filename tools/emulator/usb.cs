// The USB port of the nRF52840, as the serial console sees it.
using System;
using System.Collections.Generic;
using System.Text;
using Antmicro.Renode.Core;
using Antmicro.Renode.Logging;
using Antmicro.Renode.Time;

namespace Antmicro.Renode.Peripherals.Terp
{
    /// The USB port, with a computer on it that opens the serial console.
    public class NordicUsb : NordicBlock
    {
        public NordicUsb(IMachine machine) : base(machine)
        {
        }

        public override void Reset()
        {
            base.Reset();
            setup.Clear();
            typed.Clear();
            sending = null;
            Open = false;
        }

        /// Types a line on the console.
        public void Type(string line)
        {
            foreach(var b in Encoding.UTF8.GetBytes(line + "\r"))
            {
                typed.Enqueue(b);
            }
            Send();
        }

        /// Gives what the console has printed since the last time.
        public string Printed()
        {
            var text = Encoding.UTF8.GetString(printed.ToArray());
            printed.Clear();
            return text;
        }

        public bool Open { get; private set; }

        protected override void Task(long offset)
        {
            if(offset >= 0x04 && offset <= 0x20)
            {
                TakeFrom((int)(offset - 0x04) / 4);
            }
            else if(offset >= 0x28 && offset <= 0x44)
            {
                GiveTo((int)(offset - 0x28) / 4);
            }
            else if(offset == 0x4C)
            {
                sending = LineCoding;
                Values[0x4A0 / 4] = (uint)sending.Length;
                Event(0x128);
            }
            else if(offset == 0x50)
            {
                NextRequest();
            }
            else if(offset == 0x54)
            {
                this.Log(LogLevel.Error, "The board refused a USB request");
                NextRequest();
            }
        }

        protected override void Set(long offset, uint value)
        {
            switch(offset)
            {
            case 0x400:
            case 0x46C:
                Values[offset / 4] &= ~value;
                return;
            }
            base.Set(offset, value);
            if(offset == 0x500 && value == 1)
            {
                Values[0x400 / 4] |= 1u << 11;
                Event(0x158);
            }
            else if(offset == 0x504 && value == 1)
            {
                Event(0x100);
                // SET_CONFIGURATION, SET_LINE_CODING and SET_CONTROL_LINE_STATE with DTR.
                setup.Enqueue(new byte[] { 0x00, 0x09, 1, 0, 0, 0, 0, 0 });
                setup.Enqueue(new byte[] { 0x21, 0x20, 0, 0, 0, 0, 7, 0 });
                setup.Enqueue(new byte[] { 0x21, 0x22, 3, 0, 0, 0, 0, 0 });
                Machine.ScheduleAction(TimeInterval.FromMilliseconds(100), _ => NextRequest());
            }
            else if(offset >= 0x4A0 && offset <= 0x4BC)
            {
                sending = null;
                Send();
            }
        }

        private void NextRequest()
        {
            if(setup.Count == 0)
            {
                Open = true;
                Send();
                return;
            }
            var request = setup.Dequeue();
            for(var i = 0; i < 8; i++)
            {
                Values[(0x480 + i * 4) / 4] = request[i];
            }
            Event(0x15C);
        }

        private void TakeFrom(int endpoint)
        {
            var at = (0x600 + endpoint * 0x14) / 4;
            printed.AddRange(Machine.GetSystemBus(this).ReadBytes(Values[at], (int)Values[at + 1]));
            Values[at + 2] = Values[at + 1];
            Event(0x108 + endpoint * 4);
            Machine.ScheduleAction(TimeInterval.FromMicroseconds(100), _ =>
            {
                Values[0x46C / 4] |= 1u << endpoint;
                Event(0x160);
            });
        }

        private void GiveTo(int endpoint)
        {
            var at = (0x700 + endpoint * 0x14) / 4;
            if(sending != null)
            {
                Machine.GetSystemBus(this).WriteBytes(sending, Values[at]);
                Values[at + 2] = (uint)sending.Length;
            }
            Event(0x130 + endpoint * 4);
        }

        private void Send()
        {
            var endpoints = Values[0x514 / 4] & 0xFE;
            if(!Open || sending != null || typed.Count == 0 || endpoints == 0)
            {
                return;
            }
            var endpoint = (int)Math.Log2(endpoints);
            sending = new byte[Math.Min(typed.Count, 64)];
            for(var i = 0; i < sending.Length; i++)
            {
                sending[i] = typed.Dequeue();
            }
            Values[(0x4A0 + endpoint * 4) / 4] = (uint)sending.Length;
            Values[0x46C / 4] |= 1u << (16 + endpoint);
            Event(0x160);
        }

        // 115200 baud, 8 data bits.
        private static readonly byte[] LineCoding = { 0x00, 0xC2, 0x01, 0x00, 0, 0, 8 };
        private readonly Queue<byte[]> setup = new Queue<byte[]>();
        private readonly Queue<byte> typed = new Queue<byte>();
        private readonly List<byte> printed = new List<byte>();
        private byte[] sending;
    }
}
