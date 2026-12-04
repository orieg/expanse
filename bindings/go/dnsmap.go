package expanse

import (
	"errors"
	"fmt"
	"unsafe"
)

const (
	// WireNameMax is EXPANSE_DNS_WIRE_NAME_MAX: the maximum length in octets of
	// an uncompressed DNS wire name, root label included.
	WireNameMax = 255
	// LabelMax is EXPANSE_DNS_LABEL_MAX: the maximum length in octets of a
	// single DNS label.
	LabelMax = 63
)

// expanse_dns_insert_status values (include/expanse.h).
const (
	dnsInsertInserted  int32 = 0
	dnsInsertReplaced  int32 = 1
	dnsInsertTruncated int32 = 2
	dnsInsertBadLabel  int32 = 3
	dnsInsertTooLong   int32 = 4
	dnsInsertInvalid   int32 = 5
)

// ErrDnsWireName is wrapped by every error returned from (*DnsMap).Set and
// (*DnsMap).Insert when a byte slice is not an absolute, uncompressed wire name.
var ErrDnsWireName = errors.New("expanse: invalid DNS wire name")

var (
	// ErrDnsTruncated reports an empty slice or one that does not end at its root label.
	ErrDnsTruncated = fmt.Errorf("%w: empty or missing root label", ErrDnsWireName)
	// ErrDnsBadLabel reports a label length octet above 63.
	ErrDnsBadLabel = fmt.Errorf("%w: label length octet above 63", ErrDnsWireName)
	// ErrDnsTooLong reports a wire name longer than 255 octets.
	ErrDnsTooLong = fmt.Errorf("%w: wire name exceeds 255 octets", ErrDnsWireName)
	// ErrDnsInvalid reports a freed/null map handle or unreadable name argument.
	ErrDnsInvalid = fmt.Errorf("%w: invalid handle or name argument", ErrDnsWireName)
)

func dnsInsertStatusErr(status int32) error {
	switch status {
	case dnsInsertInserted, dnsInsertReplaced:
		return nil
	case dnsInsertTruncated:
		return ErrDnsTruncated
	case dnsInsertBadLabel:
		return ErrDnsBadLabel
	case dnsInsertTooLong:
		return ErrDnsTooLong
	case dnsInsertInvalid:
		return ErrDnsInvalid
	default:
		return fmt.Errorf("%w: status %d", ErrDnsWireName, status)
	}
}

func dnsNamePtr(name []byte) unsafe.Pointer {
	if len(name) == 0 {
		return nil
	}
	return unsafe.Pointer(&name[0])
}
